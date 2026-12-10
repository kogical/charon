//! Honest, step-adaptive square visualizers (`~240×240px`) for the Install / Update / Warmup
//! pipeline.
//!
//! Three modes share the exact same obsidian well container:
//! 1. **Rust compilation** — dynamic square-packed wafer map of Cargo units, deterministically
//!    shuffled, with a 250ms Gold flash easing into Violet (rebuilt) or Violet Dark (cached).
//! 2. **WASM download & AOT compile** — block-fill grid during download (when total bytes are
//!    known), switching to a parallel-core scan field (one thin horizontal lane per active CPU
//!    thread) during Cranelift `Module::new` (never faking a `%` bar).
//! 3. **WebGPU shader & pipeline warmup** — 16×16 live spark lattice where shaders spark Gold and
//!    pipelines spark Violet as they compile, settling on the first presented frame.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Corners, IntoElement, Pixels, Point, SharedString, Styled as _, Window, canvas, fill,
    point, px, size,
};

use crate::theme;

/// Outer size of the centerpiece visualizer square (matching Stitch's ~310px wafer grid).
pub(crate) const CANVAS_SIZE: f32 = 310.;
/// Inner padding inside the canvas (the outer well container supplies the 16px frame & border).
const INNER_PAD: f32 = 0.;
/// Duration of the Gold → Violet completion flash on freshly compiled crates.
const FLASH_DURATION: Duration = Duration::from_millis(260);
/// Side length of the WASM download / shader spark lattice (16×16 = 256 cells).
const LATTICE_SIDE: usize = 16;

// --- Dynamic square-packing layout ----------------------------------------------------------

/// Computed cell layout for `n` items packed cleanly into a square of `inner_size × inner_size`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GridLayout {
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    pub(crate) cell_w: f32,
    pub(crate) cell_h: f32,
    pub(crate) gap: f32,
    pub(crate) count: usize,
}

impl GridLayout {
    /// Finds `(cols, rows)` near `sqrt(n)` minimizing empty remainder cells while keeping cells
    /// nearly square, then computes exact cell dimensions + gap to fill `inner_size` edge-to-edge.
    #[expect(clippy::cast_precision_loss, reason = "grid counts are small")]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "sqrt bounds are positive and small"
    )]
    pub(crate) fn pack(count: usize, inner_size: f32) -> Self {
        let count = count.max(1);
        let root = (count as f32).sqrt();
        let min_cols = ((root * 0.72).floor() as usize).max(1);
        let max_cols = ((root * 1.40).ceil() as usize).clamp(min_cols, count);

        let mut best = (min_cols, count.div_ceil(min_cols));
        let mut best_score = f32::INFINITY;

        for cols in min_cols..=max_cols {
            let rows = count.div_ceil(cols);
            let gap = gap_for(cols.max(rows));
            let cell_w = (inner_size - gap * cols.saturating_sub(1) as f32) / cols as f32;
            let cell_h = (inner_size - gap * rows.saturating_sub(1) as f32) / rows as f32;
            if cell_w <= 1. || cell_h <= 1. {
                continue;
            }
            let remainder = cols * rows - count;
            let rem_ratio = remainder as f32 / count as f32;
            let aspect = (cell_w / cell_h).max(cell_h / cell_w) - 1.0;
            // Strongly prefer minimal wasted cells while keeping cells nearly square.
            let score = rem_ratio * 2.6 + aspect * 0.9;
            if score < best_score {
                best_score = score;
                best = (cols, rows);
            }
        }

        let (cols, rows) = best;
        let gap = gap_for(cols.max(rows));
        let cell_w = ((inner_size - gap * cols.saturating_sub(1) as f32) / cols as f32).max(1.);
        let cell_h = ((inner_size - gap * rows.saturating_sub(1) as f32) / rows as f32).max(1.);
        Self {
            cols,
            rows,
            cell_w,
            cell_h,
            gap,
            count,
        }
    }

    /// Top-left `(x, y)` relative to the inner origin for cell index `idx` (`0..self.count`).
    /// If the final row has fewer than `cols` items, it is centered horizontally.
    #[expect(clippy::cast_precision_loss, reason = "grid indices are small")]
    pub(crate) fn cell_origin(&self, idx: usize) -> (f32, f32) {
        let row = idx / self.cols;
        let col = idx % self.cols;
        let mut x = col as f32 * (self.cell_w + self.gap);
        if row == self.rows - 1 {
            let last_row_count = self.count - row * self.cols;
            if last_row_count < self.cols {
                let missing = self.cols - last_row_count;
                x += missing as f32 * (self.cell_w + self.gap) * 0.5;
            }
        }
        let y = row as f32 * (self.cell_h + self.gap);
        (x, y)
    }

    /// Hit-tests a point relative to the inner square origin, returning the cell index if inside.
    #[expect(clippy::cast_precision_loss, reason = "grid indices are small")]
    pub(crate) fn hit_test(&self, rel_x: f32, rel_y: f32) -> Option<usize> {
        if rel_x < 0. || rel_y < 0. {
            return None;
        }
        let step_y = self.cell_h + self.gap;
        let row = (rel_y / step_y).floor();
        if row < 0. {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked non-negative"
        )]
        let row = row as usize;
        if row >= self.rows {
            return None;
        }
        let row_y = row as f32 * step_y;
        if rel_y > row_y + self.cell_h {
            return None;
        }
        let row_count = if row == self.rows - 1 {
            self.count - row * self.cols
        } else {
            self.cols
        };
        let offset_x = if row_count < self.cols {
            (self.cols - row_count) as f32 * (self.cell_w + self.gap) * 0.5
        } else {
            0.
        };
        let adj_x = rel_x - offset_x;
        if adj_x < 0. {
            return None;
        }
        let step_x = self.cell_w + self.gap;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked non-negative"
        )]
        let col = (adj_x / step_x).floor() as usize;
        if col >= row_count {
            return None;
        }
        let col_x = col as f32 * step_x;
        if adj_x > col_x + self.cell_w {
            return None;
        }
        Some(row * self.cols + col)
    }
}

fn gap_for(max_dim: usize) -> f32 {
    if max_dim <= 18 {
        3.0
    } else if max_dim <= 28 {
        2.5
    } else {
        1.5
    }
}

/// Deterministic Fisher-Yates permutation of `0..n` using `SplitMix64`.
pub(crate) fn deterministic_shuffle(n: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut state = seed;
    let mut next_u64 = || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    for i in (1..n).rev() {
        #[expect(clippy::cast_possible_truncation, reason = "modulo small len")]
        let j = (next_u64() as usize) % (i + 1);
        order.swap(i, j);
    }
    order
}

// --- Visualizer data models -----------------------------------------------------------------

/// State of one cell in the Rust compilation wafer map.
#[derive(Debug, Clone)]
pub(crate) enum CrateCellState {
    Pending,
    Cached,
    Fresh { finished_at: Instant },
}

#[derive(Debug, Clone)]
pub(crate) struct CrateCell {
    pub(crate) state: CrateCellState,
    pub(crate) name: Option<SharedString>,
}

/// One line in the collapsible build output log.
#[derive(Debug, Clone)]
pub(crate) struct BuildLogEntry {
    pub(crate) crate_name: SharedString,
    pub(crate) cached: bool,
}

/// Live state for Step 1: Rust compilation (`cargo build -p charon-player`).
#[derive(Debug, Clone)]
pub(crate) struct RustBuildVisual {
    pub(crate) total: usize,
    pub(crate) completed: usize,
    pub(crate) cells: Vec<CrateCell>,
    shuffle: Vec<usize>,
    next_slot: usize,
    pub(crate) latest_crate: Option<SharedString>,
    pub(crate) linking: bool,
    pub(crate) recent_log: VecDeque<BuildLogEntry>,
}

impl RustBuildVisual {
    pub(crate) fn new(total: usize) -> Self {
        let total = total.max(1);
        let cells = vec![
            CrateCell {
                state: CrateCellState::Pending,
                name: None,
            };
            total
        ];
        Self {
            total,
            completed: 0,
            cells,
            shuffle: deterministic_shuffle(total, 0x000c_4a20_0001_u64),
            next_slot: 0,
            latest_crate: None,
            linking: false,
            recent_log: VecDeque::with_capacity(12),
        }
    }

    /// Records a finished Cargo compiler-artifact unit.
    pub(crate) fn record_unit(&mut self, crate_name: String, fresh: bool, is_final_bin: bool) {
        let shared: SharedString = crate_name.into();
        if self.recent_log.len() >= 10 {
            self.recent_log.pop_back();
        }
        self.recent_log.push_front(BuildLogEntry {
            crate_name: shared.clone(),
            cached: fresh,
        });

        if self.next_slot >= self.cells.len() {
            // If Cargo emitted slightly more units than metadata predicted (e.g. build scripts),
            // clamp cleanly without exceeding the packed wafer.
            self.latest_crate = Some(shared);
            if is_final_bin {
                self.linking = false;
            }
            return;
        }
        let cell_idx = self.shuffle[self.next_slot];
        self.next_slot += 1;
        self.completed = self.next_slot;
        self.cells[cell_idx] = CrateCell {
            state: if fresh {
                CrateCellState::Cached
            } else {
                CrateCellState::Fresh {
                    finished_at: Instant::now(),
                }
            },
            name: Some(shared.clone()),
        };
        self.latest_crate = Some(shared);
        if is_final_bin {
            self.linking = false;
        } else if self.completed + 1 >= self.total {
            // All dependency units are done; Cargo is now compiling/linking `charon`.
            self.linking = true;
        }
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.cells.iter().any(|c| {
            matches!(c.state, CrateCellState::Fresh { finished_at } if finished_at.elapsed() < FLASH_DURATION)
        })
    }

    /// Monospace readout line below the square.
    pub(crate) fn readout(&self, hovered_cell: Option<usize>) -> SharedString {
        if let Some(idx) = hovered_cell
            && let Some(cell) = self.cells.get(idx)
            && let Some(name) = &cell.name
        {
            let tag = match cell.state {
                CrateCellState::Cached => "cached",
                CrateCellState::Fresh { .. } => "compiled",
                CrateCellState::Pending => "pending",
            };
            return format!("{name} ({tag})").into();
        }
        if self.linking {
            return format!("Linking charon…  {} / {}", self.completed, self.total).into();
        }
        match &self.latest_crate {
            Some(name) => format!("{name}  {} / {}", self.completed, self.total).into(),
            None => format!("Preparing build graph  0 / {}", self.total).into(),
        }
    }
}

/// Live state for Step 2: WASM download + Cranelift AOT compilation.
#[derive(Debug, Clone)]
pub(crate) enum WasmBuildVisual {
    Resolving,
    Downloading {
        bytes: u64,
        total_bytes: Option<u64>,
        started_at: Instant,
    },
    Patching {
        started_at: Instant,
    },
    Compiling {
        wasm_bytes: u64,
        threads: usize,
        /// Compiled with LLVM rather than Wasmtime (Cranelift).
        llvm: bool,
        started_at: Instant,
    },
    Ready {
        elapsed_ms: u64,
        cached: bool,
    },
}

impl WasmBuildVisual {
    pub(crate) fn is_animating(&self) -> bool {
        matches!(
            self,
            Self::Resolving | Self::Patching { .. } | Self::Compiling { .. }
        ) || matches!(
            self,
            Self::Downloading {
                total_bytes: None,
                ..
            }
        )
    }

    #[expect(clippy::cast_precision_loss, reason = "byte display formatting")]
    pub(crate) fn readout(&self) -> SharedString {
        match self {
            Self::Resolving => "Resolving client build…".into(),
            Self::Downloading {
                bytes,
                total_bytes: Some(total),
                ..
            } => {
                let got_mb = *bytes as f64 / (1024. * 1024.);
                let total_mb = *total as f64 / (1024. * 1024.);
                format!("{got_mb:.1} / {total_mb:.1} MB").into()
            }
            Self::Downloading {
                bytes,
                total_bytes: None,
                ..
            } => {
                let got_mb = *bytes as f64 / (1024. * 1024.);
                format!("{got_mb:.1} MB downloaded").into()
            }
            Self::Patching { .. } => "Patching WebClient.wasm…".into(),
            Self::Compiling {
                wasm_bytes,
                threads,
                started_at,
                ..
            } => {
                let mb = *wasm_bytes as f64 / (1024. * 1024.);
                let secs = started_at.elapsed().as_secs_f64();
                format!("{mb:.1} MB · {threads} threads · {secs:.1}s").into()
            }
            Self::Ready { elapsed_ms, cached } => {
                if *cached {
                    "Loaded compiled client from cache".into()
                } else {
                    let secs = *elapsed_ms as f64 / 1000.;
                    format!("Client compiled in {secs:.1}s").into()
                }
            }
        }
    }
}

/// Kind of spark in the WebGPU shader/pipeline lattice.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SparkKind {
    Empty,
    Shader { lit_at: Instant },
    Pipeline { lit_at: Instant },
}

/// Live state for Step 3: WebGPU shader & pipeline warmup.
#[derive(Debug, Clone)]
pub(crate) struct ShaderWarmupVisual {
    pub(crate) shaders: u64,
    pub(crate) pipelines: u64,
    cells: Vec<SparkKind>,
    shuffle: Vec<usize>,
    cursor: usize,
    pub(crate) settled_at: Option<Instant>,
    pub(crate) started_at: Instant,
}

impl ShaderWarmupVisual {
    pub(crate) fn new() -> Self {
        let total = LATTICE_SIDE * LATTICE_SIDE;
        Self {
            shaders: 0,
            pipelines: 0,
            cells: vec![SparkKind::Empty; total],
            shuffle: deterministic_shuffle(total, 0x0053_4841_4445_u64),
            cursor: 0,
            settled_at: None,
            started_at: Instant::now(),
        }
    }

    pub(crate) fn record_shader(&mut self, shaders: u64, pipelines: u64) {
        self.shaders = shaders;
        self.pipelines = pipelines;
        let idx = self.shuffle[self.cursor % self.shuffle.len()];
        self.cursor += 1;
        self.cells[idx] = SparkKind::Shader {
            lit_at: Instant::now(),
        };
    }

    pub(crate) fn record_pipeline(&mut self, shaders: u64, pipelines: u64) {
        self.shaders = shaders;
        self.pipelines = pipelines;
        let idx = self.shuffle[self.cursor % self.shuffle.len()];
        self.cursor += 1;
        self.cells[idx] = SparkKind::Pipeline {
            lit_at: Instant::now(),
        };
    }

    pub(crate) fn mark_first_frame(&mut self, shaders: u64, pipelines: u64) {
        self.shaders = shaders;
        self.pipelines = pipelines;
        self.settled_at = Some(Instant::now());
    }

    pub(crate) fn is_animating(&self) -> bool {
        if self.settled_at.is_some() {
            return self
                .settled_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(450));
        }
        true
    }

    pub(crate) fn readout(&self) -> SharedString {
        if self.shaders == 0 && self.pipelines == 0 {
            let secs = self.started_at.elapsed().as_secs_f64();
            format!("Starting engine… {secs:.1}s").into()
        } else {
            format!("{} shaders · {} pipelines", self.shaders, self.pipelines).into()
        }
    }
}

/// Active visualization mode inside the single square canvas.
#[derive(Debug, Clone)]
pub(crate) enum StepVisual {
    Rust(RustBuildVisual),
    Wasm(WasmBuildVisual),
    Shaders(ShaderWarmupVisual),
}

impl StepVisual {
    pub(crate) fn is_animating(&self) -> bool {
        match self {
            Self::Rust(v) => v.is_animating(),
            Self::Wasm(v) => v.is_animating(),
            Self::Shaders(v) => v.is_animating(),
        }
    }

    pub(crate) fn readout(&self, hovered_cell: Option<usize>) -> SharedString {
        match self {
            Self::Rust(v) => v.readout(hovered_cell),
            Self::Wasm(v) => v.readout(),
            Self::Shaders(v) => v.readout(),
        }
    }

    /// Honest step progress fraction (`0.0..=1.0`) for the horizontal step bar.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "progress counts and 0..=1 ratio fit cleanly in f32"
    )]
    pub(crate) fn progress_fraction(&self) -> f32 {
        match self {
            Self::Rust(v) => (v.completed as f32 / v.total.max(1) as f32).clamp(0.04, 1.0),
            Self::Wasm(w) => match w {
                WasmBuildVisual::Resolving => 0.08,
                WasmBuildVisual::Downloading {
                    bytes,
                    total_bytes: Some(total),
                    ..
                } if *total > 0 => {
                    ((*bytes as f64 / *total as f64) as f32 * 0.55).clamp(0.08, 0.55)
                }
                WasmBuildVisual::Downloading { .. } => 0.25,
                WasmBuildVisual::Patching { .. } => 0.62,
                WasmBuildVisual::Compiling { .. } => 0.78,
                WasmBuildVisual::Ready { .. } => 1.0,
            },
            Self::Shaders(s) => {
                if s.settled_at.is_some() {
                    1.0
                } else {
                    let count = (s.shaders + s.pipelines) as f32;
                    (0.12 + (count / 220.0).min(0.82)).clamp(0.12, 0.94)
                }
            }
        }
    }
}

// --- GPUI Canvas rendering ------------------------------------------------------------------

/// Renders the centerpiece `240×240px` square canvas for the active pipeline step.
pub(crate) fn render_square(
    visual: StepVisual,
    hovered_cell: Option<usize>,
    window: &Window,
) -> impl IntoElement {
    if visual.is_animating() {
        window.request_animation_frame();
    }
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let inner = Bounds::new(
                point(bounds.left() + px(INNER_PAD), bounds.top() + px(INNER_PAD)),
                size(
                    bounds.size.width - px(INNER_PAD * 2.),
                    bounds.size.height - px(INNER_PAD * 2.),
                ),
            );
            match &visual {
                StepVisual::Rust(state) => paint_rust_wafer(inner, state, hovered_cell, window),
                StepVisual::Wasm(state) => paint_wasm(inner, state, window),
                StepVisual::Shaders(state) => paint_shader_lattice(inner, state, window),
            }
        },
    )
    .size(px(CANVAS_SIZE))
}

fn paint_rust_wafer(
    inner: Bounds<Pixels>,
    state: &RustBuildVisual,
    hovered_cell: Option<usize>,
    window: &mut Window,
) {
    let side = f32::from(inner.size.width.min(inner.size.height));
    let layout = GridLayout::pack(state.cells.len(), side);
    let pending_bg = theme::surface_high();
    let radius = if layout.cell_w.min(layout.cell_h) >= 10. {
        px(2.5)
    } else {
        px(1.5)
    };

    for (idx, cell) in state.cells.iter().enumerate() {
        let (x, y) = layout.cell_origin(idx);
        let rect = Bounds::new(
            point(inner.left() + px(x), inner.top() + px(y)),
            size(px(layout.cell_w), px(layout.cell_h)),
        );
        let mut color = match cell.state {
            CrateCellState::Pending => pending_bg,
            CrateCellState::Cached => theme::violet_dark(),
            CrateCellState::Fresh { finished_at } => {
                let t = (finished_at.elapsed().as_secs_f32() / FLASH_DURATION.as_secs_f32())
                    .clamp(0., 1.);
                // Ease-out cubic: bright Gold flash quickly settles into crisp Violet.
                let eased = 1. - (1. - t).powi(3);
                theme::mix(theme::gold(), theme::violet(), eased)
            }
        };
        if hovered_cell == Some(idx) {
            color = theme::mix(color, theme::ink(), 0.22);
        }
        let mut quad = fill(rect, color);
        quad.corner_radii = Corners::all(radius);
        window.paint_quad(quad);
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "lattice and thread counts small"
)]
fn paint_wasm(inner: Bounds<Pixels>, state: &WasmBuildVisual, window: &mut Window) {
    let side = f32::from(inner.size.width.min(inner.size.height));
    match state {
        WasmBuildVisual::Downloading {
            bytes,
            total_bytes: Some(total),
            ..
        } if *total > 0 => {
            let total_cells = LATTICE_SIDE * LATTICE_SIDE;
            let layout = GridLayout::pack(total_cells, side);
            let frac = (*bytes as f64 / *total as f64).clamp(0., 1.);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "bounded 0..=256"
            )]
            let filled = ((frac * total_cells as f64).floor() as usize).min(total_cells);
            let pending_bg = theme::surface_high();

            for idx in 0..total_cells {
                let (x, y) = layout.cell_origin(idx);
                let rect = Bounds::new(
                    point(inner.left() + px(x), inner.top() + px(y)),
                    size(px(layout.cell_w), px(layout.cell_h)),
                );
                let color = if idx < filled {
                    theme::violet()
                } else if idx == filled && filled < total_cells {
                    theme::gold()
                } else {
                    pending_bg
                };
                let mut quad = fill(rect, color);
                quad.corner_radii = Corners::all(px(2.));
                window.paint_quad(quad);
            }
        }
        WasmBuildVisual::Compiling {
            threads,
            started_at,
            ..
        } => {
            paint_parallel_scan_field(inner, (*threads).clamp(4, 16), *started_at, window);
        }
        WasmBuildVisual::Ready { .. } => {
            let total_cells = LATTICE_SIDE * LATTICE_SIDE;
            let layout = GridLayout::pack(total_cells, side);
            for idx in 0..total_cells {
                let (x, y) = layout.cell_origin(idx);
                let rect = Bounds::new(
                    point(inner.left() + px(x), inner.top() + px(y)),
                    size(px(layout.cell_w), px(layout.cell_h)),
                );
                let mut quad = fill(rect, theme::violet());
                quad.corner_radii = Corners::all(px(2.));
                window.paint_quad(quad);
            }
        }
        WasmBuildVisual::Resolving
        | WasmBuildVisual::Patching { .. }
        | WasmBuildVisual::Downloading { .. } => {
            let started = match state {
                WasmBuildVisual::Patching { started_at }
                | WasmBuildVisual::Downloading { started_at, .. } => *started_at,
                _ => Instant::now(),
            };
            paint_parallel_scan_field(inner, 6, started, window);
        }
    }
}

/// Parallel-core scan field: thin horizontal tracks (one per active CPU thread, capped cleanly)
/// with subtle Violet and Gold traveling pulses. Honest representation of parallel Cranelift work
/// with zero fake percentage bar.
#[expect(clippy::cast_precision_loss, reason = "lane count is <= 16")]
fn paint_parallel_scan_field(
    inner: Bounds<Pixels>,
    lanes: usize,
    started_at: Instant,
    window: &mut Window,
) {
    let w = f32::from(inner.size.width);
    let h = f32::from(inner.size.height);
    let elapsed = started_at.elapsed().as_secs_f32();
    let lane_gap = 6.0_f32;
    let total_gap = lane_gap * lanes.saturating_sub(1) as f32;
    let lane_h = ((h - total_gap) / lanes as f32).clamp(3.0, 10.0);
    let used_h = lane_h * lanes as f32 + total_gap;
    let top_offset = (h - used_h) * 0.5;
    let trough_bg = theme::mix(theme::well(), theme::surface(), 0.65);

    for lane in 0..lanes {
        let y = top_offset + lane as f32 * (lane_h + lane_gap);
        let trough = Bounds::new(
            point(inner.left(), inner.top() + px(y)),
            size(px(w), px(lane_h)),
        );
        let mut tq = fill(trough, trough_bg);
        tq.corner_radii = Corners::all(px(lane_h * 0.5));
        window.paint_quad(tq);

        // Deterministic per-lane speed & phase so parallel threads feel organic, never robotic.
        let lane_u32 = u32::try_from(lane).unwrap_or(0);
        let hash = (lane_u32.wrapping_mul(2_654_435_761) >> 24) as f32 / 255.0;
        let speed = 0.28 + hash * 0.26;
        let phase = (elapsed * speed + hash * 3.7).fract();
        let pulse_w = w * (0.18 + (1.0 - hash) * 0.14);
        let x = -pulse_w + phase * (w + pulse_w);

        let clamped_left = x.max(0.);
        let clamped_right = (x + pulse_w).min(w);
        if clamped_right > clamped_left + 1. {
            let is_gold_lane = lane % 5 == 2;
            let base_color = if is_gold_lane {
                theme::gold().alpha(0.85)
            } else {
                theme::violet().alpha(0.92)
            };
            let pulse = Bounds::new(
                point(inner.left() + px(clamped_left), inner.top() + px(y)),
                size(px(clamped_right - clamped_left), px(lane_h)),
            );
            let mut pq = fill(pulse, base_color);
            pq.corner_radii = Corners::all(px(lane_h * 0.5));
            window.paint_quad(pq);

            // Bright leading edge glint on the pulse.
            let head_w = (lane_h * 1.4).min(clamped_right - clamped_left);
            let head_color = if is_gold_lane {
                theme::ink().alpha(0.7)
            } else {
                theme::violet_light()
            };
            let head = Bounds::new(
                point(
                    inner.left() + px(clamped_right - head_w),
                    inner.top() + px(y),
                ),
                size(px(head_w), px(lane_h)),
            );
            let mut hq = fill(head, head_color);
            hq.corner_radii = Corners::all(px(lane_h * 0.5));
            window.paint_quad(hq);
        }
    }
}

fn paint_shader_lattice(inner: Bounds<Pixels>, state: &ShaderWarmupVisual, window: &mut Window) {
    let side = f32::from(inner.size.width.min(inner.size.height));
    let layout = GridLayout::pack(state.cells.len(), side);
    let empty_bg = theme::surface_high();
    let settle_t = state
        .settled_at
        .map(|t| (t.elapsed().as_secs_f32() / 0.4).clamp(0., 1.));

    for (idx, cell) in state.cells.iter().enumerate() {
        let (x, y) = layout.cell_origin(idx);
        let rect = Bounds::new(
            point(inner.left() + px(x), inner.top() + px(y)),
            size(px(layout.cell_w), px(layout.cell_h)),
        );
        let color = match *cell {
            SparkKind::Empty => empty_bg,
            SparkKind::Shader { lit_at } => {
                let t = (lit_at.elapsed().as_secs_f32() / 0.35).clamp(0., 1.);
                let settled = theme::mix(theme::gold(), theme::gold_dark(), 0.22);
                let mut c = theme::mix(theme::ink(), settled, 1. - (1. - t).powi(2));
                if let Some(st) = settle_t {
                    c = theme::mix(c, theme::gold(), (1. - st) * 0.35);
                }
                c
            }
            SparkKind::Pipeline { lit_at } => {
                let t = (lit_at.elapsed().as_secs_f32() / 0.35).clamp(0., 1.);
                let mut c = theme::mix(
                    theme::violet_light(),
                    theme::violet(),
                    1. - (1. - t).powi(2),
                );
                if let Some(st) = settle_t {
                    c = theme::mix(c, theme::violet_light(), (1. - st) * 0.3);
                }
                c
            }
        };
        let mut quad = fill(rect, color);
        quad.corner_radii = Corners::all(px(2.));
        window.paint_quad(quad);
    }
}

/// Converts a mouse position inside the `CANVAS_SIZE × CANVAS_SIZE` box to a Rust wafer cell index.
pub(crate) fn hit_test_rust_cell(local_pos: Point<Pixels>, cell_count: usize) -> Option<usize> {
    let rel_x = f32::from(local_pos.x) - INNER_PAD;
    let rel_y = f32::from(local_pos.y) - INNER_PAD;
    let inner_size = CANVAS_SIZE - INNER_PAD * 2.;
    GridLayout::pack(cell_count, inner_size).hit_test(rel_x, rel_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::cast_precision_loss, reason = "test grid counts are small")]
    fn grid_pack_minimizes_wasted_space_and_stays_near_square() {
        for n in [1, 7, 16, 42, 120, 287, 412, 650] {
            let layout = GridLayout::pack(n, 224.0);
            assert!(layout.cols * layout.rows >= n);
            let aspect = (layout.cell_w / layout.cell_h).max(layout.cell_h / layout.cell_w);
            assert!(
                aspect < 1.65,
                "n={n} produced aspect {aspect:.2} ({}x{})",
                layout.cols,
                layout.rows
            );
            let used_w = layout.cols as f32 * layout.cell_w
                + layout.cols.saturating_sub(1) as f32 * layout.gap;
            assert!((used_w - 224.0).abs() < 0.05);
        }
    }

    #[test]
    fn shuffle_is_a_valid_permutation() {
        let mut s = deterministic_shuffle(200, 42);
        assert_eq!(s.len(), 200);
        s.sort_unstable();
        assert_eq!(s, (0..200).collect::<Vec<_>>());
    }
}
