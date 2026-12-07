--!strict
const CameraPath = require("../CameraPath")

-- A built render scene. The orchestrator plays `keys` with the camera, calls `update` every
-- frame with seconds since the scene started, and `destroy`s it afterwards.
export type Built = {
	-- Nil when the scene drives the camera itself (the lobby statue orbit).
	keys: { CameraPath.Key }?,
	update: ((t: number) -> ())?,
	destroy: () -> (),
	-- Counts and build details reported with the result.
	info: { [string]: unknown },
	-- Extra measurements over the measured window: `begin` is called when it starts and
	-- `finish` when it ends; the returned table is reported as the result's `metrics`.
	measure: { begin: () -> (), finish: () -> { [string]: unknown } }?,
	-- Shadow scenes ask for Future lighting.
	shadows: boolean,
	clockTime: number?,
	-- Where Roam puts the character.
	spawn: CFrame?,
}

-- Run parameters a scene is built for: the run seed (each scene derives its own generators
-- from it) and the scene's total time, warm-up plus measured.
export type Run = { read seed: number, read durationS: number }

export type RenderScene = {
	-- Every variant, run when launchData asks for `"variants": "all"` (profiling a client's
	-- scaling); otherwise only `compare` runs (comparing clients). Nil `compare` runs them all.
	read variants: { string },
	read compare: { string }?,
	read buildAsync: (variant: string, run: Run) -> Built,
	-- False for scenes reported on their own, outside the overall score (default true).
	read scored: boolean?,
}

return {}
