//! Scripted input (`charon run --input "<seconds> <action>"`), for testing input without a
//! person at the keyboard. Events go through the same path as the window's (`input::send`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, bail};
use charon_host::input::{self, Event};

/// One scripted input step.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    at: Duration,
    events: Vec<(Duration, Event)>,
}

fn num(it: &mut std::str::SplitWhitespace<'_>, what: &str) -> anyhow::Result<f64> {
    it.next()
        .with_context(|| format!("missing {what}"))?
        .parse()
        .with_context(|| format!("bad {what}"))
}

fn parse_one(s: &str) -> anyhow::Result<Step> {
    let mut it = s.split_whitespace();
    let at = Duration::from_secs_f64(num(&mut it, "time")?);
    let action = it.next().context("missing action")?;
    let now = Duration::ZERO;
    let events = match action {
        "move" => {
            let (x, y) = (num(&mut it, "x")?, num(&mut it, "y")?);
            vec![(now, Event::CursorMoved { x, y })]
        }
        "click" => {
            let (x, y) = (num(&mut it, "x")?, num(&mut it, "y")?);
            let button = it.next().map_or(Ok(0), str::parse).context("bad button")?;
            vec![
                (now, Event::CursorMoved { x, y }),
                (
                    Duration::from_millis(50),
                    Event::Button {
                        pressed: true,
                        button,
                    },
                ),
                (
                    Duration::from_millis(150),
                    Event::Button {
                        pressed: false,
                        button,
                    },
                ),
            ]
        }
        "key" => {
            let code = it.next().context("missing key code")?;
            let hold = it.next().map_or(Ok(0.1), str::parse).context("bad hold")?;
            vec![
                (now, Event::Key(input::key_from_code(code, true))),
                (
                    Duration::from_secs_f64(hold),
                    Event::Key(input::key_from_code(code, false)),
                ),
            ]
        }
        "down" | "up" => {
            let code = it.next().context("missing key code")?;
            vec![(
                now,
                Event::Key(input::key_from_code(code, action == "down")),
            )]
        }
        "wheel" => vec![(
            now,
            Event::Wheel {
                dx: 0.0,
                dy: num(&mut it, "dy")?,
            },
        )],
        "type" => {
            let text = it.collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                bail!("missing text");
            }
            let mut evs = Vec::with_capacity(text.chars().count() * 2);
            for (i, ch) in text.chars().enumerate() {
                let t = Duration::from_millis(i as u64 * 40);
                evs.push((t, Event::Key(input::key_from_char(ch, true))));
                evs.push((
                    t + Duration::from_millis(20),
                    Event::Key(input::key_from_char(ch, false)),
                ));
            }
            evs
        }
        "ime" => {
            let text = it.collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                bail!("missing text");
            }
            vec![(now, Event::ImeCommit(text))]
        }
        a => bail!("unknown action {a:?}"),
    };
    Ok(Step { at, events })
}

/// Parse `--input` arguments.
pub(crate) fn parse(args: &[String]) -> anyhow::Result<Vec<Step>> {
    let mut steps = args
        .iter()
        .map(|a| parse_one(a).with_context(|| format!("--input {a:?}")))
        .collect::<anyhow::Result<Vec<_>>>()?;
    steps.sort_by_key(|s| s.at);
    Ok(steps)
}

/// Play `steps` on a background thread, timed from engine start-up.
pub(crate) fn spawn(rt: &Arc<charon_host::Runtime>, steps: Vec<Step>) -> anyhow::Result<()> {
    let rt = Arc::clone(rt);
    std::thread::Builder::new()
        .name("input-script".into())
        .spawn(move || {
            let mut timed: Vec<(Duration, Event)> = steps
                .into_iter()
                .flat_map(|s| s.events.into_iter().map(move |(d, e)| (s.at + d, e)))
                .collect();
            timed.sort_by_key(|(t, _)| *t);
            for (t, ev) in timed {
                if let Some(wait) = t.checked_sub(rt.started.elapsed()) {
                    std::thread::sleep(wait);
                }
                tracing::info!("scripted input at {:.1}s: {ev:?}", t.as_secs_f64());
                input::send(&rt, ev);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps() {
        let s = parse(&["20 key KeyW 2".into(), "10 click 640 455".into()]).expect("parse");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].at, Duration::from_secs(10));
        assert_eq!(s[0].events.len(), 3);
        assert_eq!(s[1].events[1].0, Duration::from_secs(2));
        assert!(parse(&["1 jump".into()]).is_err());
    }
}
