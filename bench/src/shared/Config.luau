--!strict
-- Styx run configuration: scene list, timings, and the launchData contract shared by the
-- server (which reads Player:GetJoinData) and the client (which runs the scenes).
const HttpService = game:GetService("HttpService")

export type SceneId = "town" | "geometry" | "effects" | "luau"
export type Mode = "auto" | "manual"

export type Launch = {
	read mode: Mode,
	read run: string,
	read client: string,
	read scenes: { SceneId },
	-- False when the place was joined without launchData (auto-run after a countdown).
	read fromLaunchData: boolean,
}

const ALL_SCENES: { SceneId } = { "town", "geometry", "effects", "luau" }

const Config = {
	SUITE = "styx",
	-- Bump when a scene changes in a way that makes results incomparable with older runs.
	SUITE_VERSION = 1,
	SEED = 20261206,
	WARMUP_S = 5,
	MEASURE_S = 30,
	COUNTDOWN_S = 10,
	-- Player attribute the server sets to the raw launchData string ("" when absent).
	LAUNCH_ATTRIBUTE = "StyxLaunch",
	ALL_SCENES = ALL_SCENES,
}

const function asSceneId(value: unknown): SceneId?
	if typeof(value) ~= "string" then
		return nil
	end
	for _, id in ALL_SCENES do
		if id == value then
			return id
		end
	end
	return nil
end

const function defaults(fromLaunchData: boolean): Launch
	return {
		mode = "auto",
		run = "",
		client = "",
		scenes = table.clone(ALL_SCENES),
		fromLaunchData = fromLaunchData,
	}
end

-- Parse launchData. Anything missing or invalid falls back to the defaults (all scenes, auto).
function Config.parseLaunch(raw: string): Launch
	if raw == "" then
		return defaults(false)
	end
	const ok, decoded = pcall(HttpService.JSONDecode, HttpService, raw)
	if not ok or typeof(decoded) ~= "table" then
		warn("[Styx] launchData is not a JSON object; using defaults")
		return defaults(true)
	end
	-- Type boundary: JSONDecode returns any; every field is checked below.
	const data = decoded :: { [string]: unknown }
	const scenes: { SceneId } = {}
	const rawScenes = data.scenes
	if typeof(rawScenes) == "table" then
		for _, value in rawScenes :: { unknown } do
			const id = asSceneId(value)
			if id then
				table.insert(scenes, id)
			else
				warn(`[Styx] unknown scene {tostring(value)} in launchData`)
			end
		end
	end
	return {
		mode = if data.mode == "manual" then "manual" else "auto",
		run = if typeof(data.run) == "string" then data.run else "",
		client = if typeof(data.client) == "string" then data.client else "",
		scenes = if #scenes > 0 then scenes else table.clone(ALL_SCENES),
		fromLaunchData = true,
	}
end

return Config
