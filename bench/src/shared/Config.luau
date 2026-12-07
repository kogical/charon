--!strict
-- Styx run configuration: scene list, timings, and the launchData contract shared by the
-- server (which reads Player:GetJoinData) and the client (which runs the scenes).
const HttpService = game:GetService("HttpService")

export type SceneId = "town" | "geometry" | "effects" | "physics" | "replication" | "luau"
export type Mode = "auto" | "manual"

export type Launch = {
	read mode: Mode,
	read run: string,
	read client: string,
	read scenes: { SceneId },
	-- Run parameters; launchData or the menu can override the defaults below.
	read seed: number,
	read warmupS: number,
	read measureS: number,
	-- Every variant of each scene instead of the comparison set (launchData `"variants": "all"`).
	read allVariants: boolean,
	-- False when the place was joined without launchData (auto-run after a countdown).
	read fromLaunchData: boolean,
}

const ALL_SCENES: { SceneId } = { "town", "geometry", "effects", "physics", "replication", "luau" }

const Config = {
	SUITE = "styx",
	-- Bump when a scene changes in a way that makes results incomparable with older runs.
	SUITE_VERSION = 3,
	-- Defaults; results from other values are flagged as non-standard (`standard = false`).
	SEED = 20261206,
	WARMUP_S = 5,
	MEASURE_S = 30,
	-- Accepted ranges for overrides; values outside are clamped.
	WARMUP_RANGE = { min = 0, max = 120 },
	MEASURE_RANGE = { min = 1, max = 600 },
	COUNTDOWN_S = 15,
	-- Unique CSG unions the server builds for the scenes (ReplicatedStorage.<POOL_FOLDER>, with
	-- the built count in the POOL_COUNT_ATTRIBUTE attribute). Always from SEED, not the run seed.
	POOL_FOLDER = "StyxTemplates",
	POOL_COUNT_ATTRIBUTE = "UniqueCount",
	POOL_SIZE = 2400,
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
		seed = Config.SEED,
		warmupS = Config.WARMUP_S,
		measureS = Config.MEASURE_S,
		allVariants = false,
		fromLaunchData = fromLaunchData,
	}
end

-- A seed: any integer that fits a double exactly. Returns nil for anything else.
function Config.toSeed(value: unknown): number?
	const n = if typeof(value) == "string" then tonumber(value) else value
	if typeof(n) ~= "number" or n ~= n or math.abs(n) > 2 ^ 53 then
		return nil
	end
	return math.floor(n)
end

-- Seconds clamped to `range`, or nil when `value` is not a number.
function Config.toSeconds(value: unknown, range: { min: number, max: number }): number?
	const n = if typeof(value) == "string" then tonumber(value) else value
	if typeof(n) ~= "number" or n ~= n then
		return nil
	end
	return math.clamp(n, range.min, range.max)
end

-- Whether a run used the default seed and timings, so its results compare with other runs.
function Config.isStandard(launch: Launch): boolean
	return launch.seed == Config.SEED
		and launch.warmupS == Config.WARMUP_S
		and launch.measureS == Config.MEASURE_S
		and not launch.allVariants
end

-- A copy of `launch` with new run parameters (from the menu).
function Config.withParams(launch: Launch, seed: number, warmupS: number, measureS: number): Launch
	return {
		mode = launch.mode,
		run = launch.run,
		client = launch.client,
		scenes = launch.scenes,
		seed = seed,
		warmupS = warmupS,
		measureS = measureS,
		allVariants = launch.allVariants,
		fromLaunchData = launch.fromLaunchData,
	}
end

-- Some clients hand the deep link's launchData over still percent-encoded (Sober does).
const function percentDecode(s: string): string
	return (
		string.gsub(string.gsub(s, "%+", " "), "%%(%x%x)", function(hex: string): string
			return string.char(tonumber(hex, 16) :: number)
		end)
	)
end

const function decodeObject(raw: string): { [string]: unknown }?
	const ok, decoded = pcall(HttpService.JSONDecode, HttpService, raw)
	-- Type boundary: JSONDecode returns any; every field is checked by the caller.
	return if ok and typeof(decoded) == "table" then decoded :: { [string]: unknown } else nil
end

-- Parse launchData. Anything missing or invalid falls back to the defaults (all scenes, auto).
function Config.parseLaunch(raw: string): Launch
	if raw == "" then
		return defaults(false)
	end
	const data = decodeObject(raw) or decodeObject(percentDecode(raw))
	if not data then
		warn(`[Styx] launchData is not a JSON object; using defaults: {string.sub(raw, 1, 120)}`)
		return defaults(true)
	end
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
		seed = Config.toSeed(data.seed) or Config.SEED,
		warmupS = Config.toSeconds(data.warmup_s, Config.WARMUP_RANGE) or Config.WARMUP_S,
		measureS = Config.toSeconds(data.measure_s, Config.MEASURE_RANGE) or Config.MEASURE_S,
		allVariants = data.variants == "all",
		fromLaunchData = true,
	}
end

return Config
