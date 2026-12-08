--!strict
-- Styx client: reads the launch config, shows the menu or auto-runs, plays each scene's camera
-- path (warm-up, then a measured window), and reports every result as a `STYX {json}` line.
const Lighting = game:GetService("Lighting")
const Players = game:GetService("Players")
const RunService = game:GetService("RunService")
const StarterGui = game:GetService("StarterGui")

const CameraPath = require("@self/CameraPath")
const Character = require("@self/Character")
const ClientInfo = require("@self/ClientInfo")
const Config = require("@game/ReplicatedStorage/Shared/Config")
const Effects = require("@self/Scenes/Effects")
const EngineStats = require("@self/EngineStats")
const FrameRecorder = require("@self/FrameRecorder")
const Geometry = require("@self/Scenes/Geometry")
const Microbench = require("@self/Scenes/Microbench")
const Physics = require("@self/Scenes/Physics")
const Replication = require("@self/Scenes/Replication")
const Report = require("@self/Report")
const Town = require("@self/Scenes/Town")
const Types = require("@self/Scenes/Types")
const Ui = require("@self/Ui")

type SceneSummary = { scene: string, fps: number, scored: boolean, rows: { Ui.ResultRow } }

const RENDER_SCENES: { [string]: Types.RenderScene } = {
	town = Town,
	geometry = Geometry,
	effects = Effects,
	physics = Physics,
	replication = Replication,
}
const HUD_INTERVAL_S = 0.5

const player = Players.LocalPlayer
local running = false

const function round(value: number, digits: number?): number?
	return Report.round(value, digits)
end

const function geomean(values: { number }): number
	if #values == 0 then
		return 0
	end
	local logSum = 0
	for _, v in values do
		logSum += math.log(math.max(v, 1e-6))
	end
	return math.exp(logSum / #values)
end

const function clientInfo(launch: Config.Launch): { [string]: unknown }
	const info = ClientInfo.collect()
	info.mode = launch.mode
	info.scenes = launch.scenes
	info.from_launch_data = launch.fromLaunchData
	info.seed = launch.seed
	info.warmup_s = launch.warmupS
	info.measure_s = launch.measureS
	info.all_variants = launch.allVariants
	info.standard = Config.isStandard(launch)
	info.since_first_frame_s = round(FrameRecorder.sinceFirstFrame())
	return info
end

const function setCoreGui(enabled: boolean)
	-- Core UI (chat, player list) differs between clients; hide it while measuring.
	pcall(function()
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.All, enabled)
	end)
end

type LightingState = { clockTime: number, globalShadows: boolean }

-- Lighting.Technology is fixed by the place (game scripts can't read or write it); scenes only
-- change shadows and time of day.
const function applyLighting(built: Types.Built): LightingState
	const saved: LightingState = {
		clockTime = Lighting.ClockTime,
		globalShadows = Lighting.GlobalShadows,
	}
	if built.shadows then
		Lighting.GlobalShadows = true
	end
	if built.clockTime then
		Lighting.ClockTime = built.clockTime
	end
	return saved
end

const function restoreLighting(saved: LightingState)
	Lighting.ClockTime = saved.clockTime
	Lighting.GlobalShadows = saved.globalShadows
end

-- Per-frame scene animation, driven from Heartbeat with seconds since `start`.
const function animate(built: Types.Built, start: number): RBXScriptConnection?
	const update = built.update
	if not update then
		return nil
	end
	return RunService.Heartbeat:Connect(function()
		update(os.clock() - start)
	end)
end

-- Live stats overlay, refreshed every HUD_INTERVAL_S; returns a function that hides it.
const function startHud(): () -> ()
	local frames = 0
	local since = os.clock()
	local active = true
	const conn = RunService.RenderStepped:Connect(function()
		frames += 1
	end)
	task.spawn(function()
		while active do
			task.wait(HUD_INTERVAL_S)
			if not active then
				break
			end
			const now = os.clock()
			Ui.setHud(EngineStats.hudText(frames / (now - since)))
			frames = 0
			since = now
		end
	end)
	return function()
		active = false
		conn:Disconnect()
		Ui.setHud("")
	end
end

const function runVariantAsync(
	id: string,
	scene: Types.RenderScene,
	variant: string,
	launch: Config.Launch
): { [string]: unknown }
	const label = if variant == "default" then id else `{id} {variant}`
	Ui.setStatus(`Building {label}…`)
	Report.emit("scene_build", { scene = id, variant = variant })
	const duration = launch.warmupS + launch.measureS
	const buildStart = os.clock()
	const built = scene.buildAsync(variant, { seed = launch.seed, durationS = duration })
	const buildMs = (os.clock() - buildStart) * 1000
	const savedLighting = applyLighting(built)
	-- Let the first frames with the new content (shader and texture loads) settle into warm-up.
	task.wait()
	const start = os.clock()
	const keys = built.keys
	const stopCamera = if keys then CameraPath.play(keys, duration) else function() end
	const animation = animate(built, start)
	const stopHud = startHud()
	Ui.setStatus(`{label}: warm-up`)
	Report.emit("scene_start", { scene = id, variant = variant, build_ms = round(buildMs, 0) })
	task.wait(launch.warmupS - (os.clock() - start))
	Ui.setStatus(`{label}: measuring`)
	FrameRecorder.begin()
	const measure = built.measure
	if measure then
		measure.begin()
	end
	task.wait(duration - (os.clock() - start))
	const frames = FrameRecorder.stop()
	const metrics = if measure then measure.finish() else nil
	const stats = EngineStats.sample()
	stopHud()
	stopCamera()
	if animation then
		animation:Disconnect()
	end
	built.destroy()
	restoreLighting(savedLighting)
	const result: { [string]: unknown } = {
		scene = id,
		variant = variant,
		fps_avg = round(frames.fps_avg),
		low1_fps = round(frames.low1_fps),
		p50_ms = round(frames.p50_ms, 3),
		p99_ms = round(frames.p99_ms, 3),
		max_ms = round(frames.max_ms, 3),
		frames = frames.frames,
		seconds = round(frames.seconds, 3),
		build_ms = round(buildMs, 0),
		info = built.info,
		stats = stats,
		metrics = metrics,
	}
	Report.emit("scene_result", result)
	return result
end

-- The result row's last column: draw calls, or for `replication` the stall per burst (or the
-- remote payload rate for `stream`).
const function rowDetail(result: { [string]: unknown }): string
	const metrics = result.metrics
	if typeof(metrics) == "table" then
		-- Type boundary: Built.measure.finish() output stored in the result.
		const m = metrics :: { [string]: unknown }
		const excess = m.excess_ms
		if typeof(excess) == "number" then
			return `{excess} ms stall per burst`
		end
		const kbps = m.payload_kbps
		return if typeof(kbps) == "number"
			then `{kbps} KB/s remote payload`
			else "? KB/s remote payload"
	end
	const stats = result.stats
	if typeof(stats) == "table" then
		-- Type boundary: EngineStats.sample() output stored in the result.
		const v = (stats :: { [string]: unknown }).draw_calls
		if typeof(v) == "number" then
			return `{v} draws`
		end
	end
	return "? draws"
end

const function runRenderSceneAsync(
	id: string,
	scene: Types.RenderScene,
	launch: Config.Launch
): SceneSummary
	const fpsValues: { number } = {}
	const rows: { Ui.ResultRow } = {}
	const variants = if launch.allVariants then scene.variants else scene.compare or scene.variants
	for _, variant in variants do
		const r = runVariantAsync(id, scene, variant, launch)
		-- Type boundary: fields written by runVariantAsync above.
		const fps = (r.fps_avg :: any) :: number? or 0
		table.insert(fpsValues, fps)
		const label = if variant == "default" then id else `{id} {variant}`
		table.insert(rows, {
			label = label,
			value = `{fps} FPS · 1% low {r.low1_fps} · p99 {r.p99_ms} ms · {rowDetail(r)}`,
		})
	end
	return { scene = id, fps = geomean(fpsValues), scored = scene.scored ~= false, rows = rows }
end

const function runMicrobenchAsync(): { Ui.ResultRow }
	Ui.setStatus("luau: microbenchmarks")
	Report.emit("scene_start", { scene = "luau", variant = "default" })
	const groups: { [string]: { number } } = {}
	Microbench.runAsync(function(r)
		Ui.setStatus(`luau: {r.group}.{r.name}`)
		Report.emit("luau_result", {
			scene = "luau",
			group = r.group,
			name = r.name,
			ops_per_s = round(r.ops_per_s, 0),
			ops = r.ops,
			seconds = round(r.seconds, 4),
		})
		groups[r.group] = groups[r.group] or {}
		table.insert(groups[r.group], r.ops_per_s)
	end)
	const rows: { Ui.ResultRow } = {}
	for _, group in { "alloc", "sched", "bridge", "compute" } do
		const values = groups[group]
		if values then
			table.insert(rows, {
				label = `luau {group} (geomean)`,
				value = `{math.floor(geomean(values) + 0.5)} ops/s`,
			})
		end
	end
	return rows
end

local showMenu: (countdown: number?) -> () = nil :: any

const function runAllAsync(launch: Config.Launch)
	if running then
		return
	end
	running = true
	setCoreGui(false)
	Character.park()
	Report.emit("run_start", clientInfo(launch))
	const summaries: { SceneSummary } = {}
	const rows: { Ui.ResultRow } = {}
	for _, id in launch.scenes do
		const scene = RENDER_SCENES[id]
		if scene then
			const s = runRenderSceneAsync(id, scene, launch)
			table.insert(summaries, s)
			for _, row in s.rows do
				table.insert(rows, row)
			end
		elseif id == "luau" then
			for _, row in runMicrobenchAsync() do
				table.insert(rows, row)
			end
		end
	end
	const perScene: { [string]: unknown } = {}
	const fpsValues: { number } = {}
	for _, s in summaries do
		perScene[s.scene] = round(s.fps)
		-- `replication` is reported on its own: its frame rate also depends on how steadily the
		-- server sends.
		if s.scored then
			table.insert(fpsValues, s.fps)
		end
	end
	const score = geomean(fpsValues)
	Report.emit("fps_series", { fps = FrameRecorder.rampSeries() })
	Report.emit("summary", { scene_fps = perScene, score = round(score) })
	Report.emit("done")
	const allVariants = if launch.allVariants then ", all variants" else ""
	table.insert(rows, 1, {
		label = "Score (geomean FPS)",
		value = if Config.isStandard(launch)
			then tostring(round(score))
			else `{round(score)} (non-standard: seed {launch.seed}, {launch.warmupS} + {launch.measureS} s{allVariants})`,
	})
	Ui.setStatus("")
	setCoreGui(true)
	running = false
	local closeResults: () -> () = function() end
	closeResults = Ui.showResults("Styx results", rows, function()
		closeResults()
		showMenu(nil)
	end)
end

const function roamAsync(launch: Config.Launch)
	setCoreGui(true)
	Ui.setStatus("Roam: building town…")
	const built = Town.buildAsync("default", { seed = launch.seed, durationS = 0 })
	const savedLighting = applyLighting(built)
	const animation = animate(built, os.clock())
	Character.free(built.spawn)
	Ui.setStatus("")
	const stopHud = startHud()
	local closeBar: () -> () = function() end
	closeBar = Ui.showRoamBar(function()
		closeBar()
		stopHud()
		if animation then
			animation:Disconnect()
		end
		Character.park()
		built.destroy()
		restoreLighting(savedLighting)
		showMenu(nil)
	end)
end

const function waitForLaunchAsync(): Config.Launch
	local raw = player:GetAttribute(Config.LAUNCH_ATTRIBUTE)
	const deadline = os.clock() + 15
	while raw == nil and os.clock() < deadline do
		player:GetAttributeChangedSignal(Config.LAUNCH_ATTRIBUTE):Wait()
		raw = player:GetAttribute(Config.LAUNCH_ATTRIBUTE)
	end
	return Config.parseLaunch(if typeof(raw) == "string" then raw else "")
end

FrameRecorder.start()
if not game:IsLoaded() then
	game.Loaded:Wait()
end
Ui.mount()
Ui.setStatus("Styx: waiting for the server…")
const launch = waitForLaunchAsync()
Report.setContext({
	suite = Config.SUITE,
	suite_version = Config.SUITE_VERSION,
	run = launch.run,
	client = launch.client,
})
ClientInfo.waitForViewportAsync(5)
Report.emit("hello", clientInfo(launch))
Ui.setStatus("")

-- The menu's run parameters; Start keeps them for later runs from the menu.
local current = launch

showMenu = function(countdown: number?)
	local cancelled = false
	local menu: Ui.MenuHandle? = nil
	const function stopCountdown()
		cancelled = true
		const m = menu
		if m then
			m.setCountdown(nil)
		end
	end
	const function close()
		cancelled = true
		if menu then
			menu.close()
		end
	end
	menu = Ui.showMenu({
		initial = {
			seed = tostring(current.seed),
			warmup = tostring(current.warmupS),
			measure = tostring(current.measureS),
		},
		onStart = function(fields)
			close()
			current = Config.withParams(
				current,
				Config.toSeed(fields.seed) or current.seed,
				Config.toSeconds(fields.warmup, Config.WARMUP_RANGE) or current.warmupS,
				Config.toSeconds(fields.measure, Config.MEASURE_RANGE) or current.measureS
			)
			task.spawn(runAllAsync, current)
		end,
		onRoam = function()
			close()
			task.spawn(roamAsync, current)
		end,
		onEdit = stopCountdown,
	})
	if countdown then
		task.spawn(function()
			for left = countdown, 1, -1 do
				if cancelled then
					return
				end
				const m = menu
				if m then
					m.setCountdown(left)
				end
				task.wait(1)
			end
			if not cancelled then
				close()
				runAllAsync(current)
			end
		end)
	end
end

player.CharacterAdded:Connect(function()
	if running then
		Character.park()
	end
end)

if launch.fromLaunchData and launch.mode == "auto" then
	runAllAsync(launch)
elseif launch.fromLaunchData then
	showMenu(nil)
else
	showMenu(Config.COUNTDOWN_S)
end
