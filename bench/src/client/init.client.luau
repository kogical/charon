--!strict
-- Styx client: reads the launch config, shows the menu or auto-runs, plays each scene's camera
-- path (warm-up, then a measured window), and reports every result as a `STYX {json}` line.
const GuiService = game:GetService("GuiService")
const Lighting = game:GetService("Lighting")
const Players = game:GetService("Players")
const RunService = game:GetService("RunService")
const StarterGui = game:GetService("StarterGui")
const UserInputService = game:GetService("UserInputService")
const Workspace = game:GetService("Workspace")

const CameraPath = require("@self/CameraPath")
const Character = require("@self/Character")
const Config = require("@game/ReplicatedStorage/Shared/Config")
const Effects = require("@self/Scenes/Effects")
const EngineStats = require("@self/EngineStats")
const FrameRecorder = require("@self/FrameRecorder")
const Geometry = require("@self/Scenes/Geometry")
const Microbench = require("@self/Scenes/Microbench")
const Report = require("@self/Report")
const Town = require("@self/Scenes/Town")
const Types = require("@self/Scenes/Types")
const Ui = require("@self/Ui")

type SceneSummary = { scene: string, fps: number, rows: { Ui.ResultRow } }

const RENDER_SCENES: { [string]: Types.RenderScene } = {
	town = Town,
	geometry = Geometry,
	effects = Effects,
}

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

const function qualityLevel(): string
	const ok, value = pcall(function(): string
		return UserSettings():GetService("UserGameSettings").SavedQualityLevel.Name
	end)
	return if ok then value else "unknown"
end

const function technology(): string
	const ok, value = pcall(function(): string
		return Lighting.Technology.Name
	end)
	return if ok then value else "unknown"
end

const function signalBehavior(): string
	const ok, value = pcall(function(): string
		-- Type boundary: SignalBehavior is missing from the type definitions.
		return ((Workspace :: any).SignalBehavior :: EnumItem).Name
	end)
	return if ok then value else "unknown"
end

const function clientVersion(): string
	const ok, value = pcall(function(): string
		return RunService:GetRobloxVersion()
	end)
	return if ok then value else "unknown"
end

const function clientInfo(launch: Config.Launch): { [string]: unknown }
	const viewport = Workspace.CurrentCamera.ViewportSize
	return {
		mode = launch.mode,
		scenes = launch.scenes,
		from_launch_data = launch.fromLaunchData,
		client_version = clientVersion(),
		place_id = game.PlaceId,
		place_version = game.PlaceVersion,
		quality = qualityLevel(),
		resolution = { math.floor(viewport.X), math.floor(viewport.Y) },
		technology = technology(),
		signal_behavior = signalBehavior(),
		touch = UserInputService.TouchEnabled,
		keyboard = UserInputService.KeyboardEnabled,
		ten_foot = GuiService:IsTenFootInterface(),
		since_first_frame_s = round(FrameRecorder.sinceFirstFrame()),
	}
end

const function setCoreGui(enabled: boolean)
	-- Core UI (chat, player list) differs between clients; hide it while measuring.
	pcall(function()
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.All, enabled)
	end)
end

type LightingState = { technology: Enum.Technology?, clockTime: number, globalShadows: boolean }

const function applyLighting(built: Types.Built): LightingState
	const saved: LightingState = {
		technology = (pcall(function()
			return Lighting.Technology
		end)) and Lighting.Technology or nil,
		clockTime = Lighting.ClockTime,
		globalShadows = Lighting.GlobalShadows,
	}
	if built.shadows then
		-- Technology may not be writable at runtime on every client; the result records what
		-- was actually in effect.
		pcall(function()
			Lighting.Technology = Enum.Technology.Future
		end)
		Lighting.GlobalShadows = true
	end
	if built.clockTime then
		Lighting.ClockTime = built.clockTime
	end
	return saved
end

const function restoreLighting(saved: LightingState)
	if saved.technology then
		const tech = saved.technology
		pcall(function()
			Lighting.Technology = tech
		end)
	end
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

const function runVariantAsync(
	id: string,
	scene: Types.RenderScene,
	variant: string
): { [string]: unknown }
	const label = if variant == "default" then id else `{id} {variant}`
	Ui.setStatus(`Building {label}…`)
	Report.emit("scene_build", { scene = id, variant = variant })
	const buildStart = os.clock()
	const built = scene.buildAsync(variant)
	const buildMs = (os.clock() - buildStart) * 1000
	const savedLighting = applyLighting(built)
	-- Let the first frames with the new content (shader and texture loads) settle into warm-up.
	task.wait()
	const start = os.clock()
	const duration = Config.WARMUP_S + Config.MEASURE_S
	const stopCamera = CameraPath.play(built.keys, duration)
	const animation = animate(built, start)
	Ui.setStatus(`{label}: warm-up`)
	Report.emit("scene_start", { scene = id, variant = variant, build_ms = round(buildMs, 0) })
	task.wait(Config.WARMUP_S - (os.clock() - start))
	Ui.setStatus(`{label}: measuring`)
	FrameRecorder.begin()
	task.wait(duration - (os.clock() - start))
	const frames = FrameRecorder.stop()
	const stats = EngineStats.sample()
	const tech = technology()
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
		technology = tech,
		info = built.info,
		stats = stats,
	}
	Report.emit("scene_result", result)
	return result
end

const function runRenderSceneAsync(id: string, scene: Types.RenderScene): SceneSummary
	const fpsValues: { number } = {}
	const rows: { Ui.ResultRow } = {}
	for _, variant in scene.variants do
		const r = runVariantAsync(id, scene, variant)
		-- Type boundary: fields written by runVariantAsync above.
		const fps = (r.fps_avg :: any) :: number? or 0
		table.insert(fpsValues, fps)
		const label = if variant == "default" then id else `{id} {variant}`
		table.insert(rows, {
			label = label,
			value = `{fps} FPS · 1% low {r.low1_fps} · p99 {r.p99_ms} ms`,
		})
	end
	return { scene = id, fps = geomean(fpsValues), rows = rows }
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
			const s = runRenderSceneAsync(id, scene)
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
		table.insert(fpsValues, s.fps)
	end
	const score = geomean(fpsValues)
	Report.emit("fps_series", { fps = FrameRecorder.rampSeries() })
	Report.emit("summary", { scene_fps = perScene, score = round(score) })
	Report.emit("done")
	table.insert(rows, 1, { label = "Score (geomean FPS)", value = tostring(round(score)) })
	Ui.setStatus("")
	setCoreGui(true)
	running = false
	local closeResults: () -> () = function() end
	closeResults = Ui.showResults("Styx results", rows, function()
		closeResults()
		showMenu(nil)
	end)
end

const function roamAsync()
	setCoreGui(true)
	Ui.setStatus("Roam: building town…")
	const built = Town.buildAsync("default")
	const savedLighting = applyLighting(built)
	const animation = animate(built, os.clock())
	Character.free(built.spawn)
	Ui.setStatus("")
	local closeBar: () -> () = function() end
	closeBar = Ui.showRoamBar(function()
		closeBar()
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
Report.emit("hello", clientInfo(launch))
Ui.setStatus("")

showMenu = function(countdown: number?)
	local cancelled = false
	local menu: Ui.MenuHandle? = nil
	const function close()
		cancelled = true
		if menu then
			menu.close()
		end
	end
	menu = Ui.showMenu(function()
		close()
		task.spawn(runAllAsync, launch)
	end, function()
		close()
		task.spawn(roamAsync)
	end)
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
				runAllAsync(launch)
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
