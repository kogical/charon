--!strict
const CameraPath = require("../CameraPath")

-- A built render scene. The orchestrator plays `keys` with the camera, calls `update` every
-- frame with seconds since the scene started, and `destroy`s it afterwards.
export type Built = {
	keys: { CameraPath.Key },
	update: ((t: number) -> ())?,
	destroy: () -> (),
	-- Counts and build details reported with the result.
	info: { [string]: unknown },
	-- Shadow scenes ask for Future lighting.
	shadows: boolean,
	clockTime: number?,
	-- Where Roam puts the character.
	spawn: CFrame?,
}

export type RenderScene = {
	read variants: { string },
	read buildAsync: (variant: string) -> Built,
}

return {}
