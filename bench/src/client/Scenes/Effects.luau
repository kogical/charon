--!strict
-- "effects": many shadow-casting PointLights and SpotLights (half of them moving), particle
-- emitters, and a heavy GUI of thousands of Frames and TextLabels updated every frame.
const Players = game:GetService("Players")
const Workspace = game:GetService("Workspace")

const Build = require("../Build")
const Types = require("./Types")

const ROOM = 360
const PILLARS = 400
const POINT_LIGHTS = 160
const SPOT_LIGHTS = 64
const EMITTERS = 120
const GUI_FRAMES = 2000
const GUI_LABELS = 1000
const LIGHT_HEIGHT = 14

type Mover = { part: BasePart, center: Vector3, radius: number, speed: number, phase: number }

const function lights(rng: Random, root: Instance): ({ Mover }, number)
	const movers: { Mover } = {}
	local n = 0
	const total = POINT_LIGHTS + SPOT_LIGHTS
	for i = 1, total do
		const center = Vector3.new(
			rng:NextNumber(-ROOM / 2, ROOM / 2),
			LIGHT_HEIGHT,
			rng:NextNumber(-ROOM / 2, ROOM / 2)
		)
		const bulb = Build.part({
			size = Vector3.new(1, 1, 1),
			cframe = CFrame.new(center),
			shape = Enum.PartType.Ball,
			color = Color3.fromHSV(rng:NextNumber(), 0.5, 1),
			material = Enum.Material.Neon,
			parent = root,
		})
		bulb.CastShadow = false
		const light: Light = if i <= POINT_LIGHTS
			then Instance.new("PointLight")
			else Instance.new("SpotLight")
		light.Shadows = true
		light.Color = bulb.Color
		light.Brightness = 2
		if light:IsA("PointLight") then
			light.Range = 22
		elseif light:IsA("SpotLight") then
			light.Range = 30
			light.Angle = 60
			light.Face = Enum.NormalId.Bottom
		end
		light.Parent = bulb
		Build.label(
			bulb,
			if i <= POINT_LIGHTS then "shadowed point light" else "shadowed spot light",
			2,
			60
		)
		n += 1
		if i % 2 == 0 then
			table.insert(movers, {
				part = bulb,
				center = center,
				radius = rng:NextNumber(4, 16),
				speed = rng:NextNumber(0.3, 1.2),
				phase = rng:NextNumber(0, math.pi * 2),
			})
		end
	end
	return movers, n
end

const function emitters(rng: Random, root: Instance)
	for _ = 1, EMITTERS do
		const holder = Build.part({
			size = Vector3.new(1, 1, 1),
			cframe = CFrame.new(
				rng:NextNumber(-ROOM / 2, ROOM / 2),
				1,
				rng:NextNumber(-ROOM / 2, ROOM / 2)
			),
			transparency = 1,
			parent = root,
		})
		const e = Instance.new("ParticleEmitter")
		e.Rate = 40
		e.Lifetime = NumberRange.new(1.5, 2.5)
		e.Speed = NumberRange.new(6, 12)
		e.SpreadAngle = Vector2.new(25, 25)
		e.Size = NumberSequence.new(1.2, 0.2)
		e.Transparency = NumberSequence.new(0.2, 1)
		e.Color = ColorSequence.new(Color3.fromHSV(rng:NextNumber(), 0.7, 1))
		e.LightEmission = 0.6
		e.Parent = holder
		Build.label(holder, "particles", 3, 60)
	end
end

type GuiState = { gui: ScreenGui, frames: { Frame }, labels: { TextLabel } }

const function heavyGui(): GuiState
	const gui = Instance.new("ScreenGui")
	gui.Name = "StyxEffectsGui"
	gui.IgnoreGuiInset = true
	gui.ResetOnSpawn = false
	gui.ScreenInsets = Enum.ScreenInsets.None
	gui.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	const frames: { Frame } = {}
	const cols = 50
	for i = 1, GUI_FRAMES do
		const f = Instance.new("Frame")
		f.BorderSizePixel = 0
		f.BackgroundTransparency = 0.7
		f.Size = UDim2.fromScale(1 / cols, 1 / (GUI_FRAMES / cols))
		f.Position =
			UDim2.fromScale(((i - 1) % cols) / cols, ((i - 1) // cols) / (GUI_FRAMES / cols))
		f.Parent = gui
		frames[i] = f
	end
	const labels: { TextLabel } = {}
	const lcols = 25
	for i = 1, GUI_LABELS do
		const l = Instance.new("TextLabel")
		l.BackgroundTransparency = 1
		l.TextColor3 = Color3.new(1, 1, 1)
		l.TextSize = 12
		l.FontFace = Font.fromEnum(Enum.Font.RobotoMono)
		l.Size = UDim2.fromScale(1 / lcols, 1 / (GUI_LABELS / lcols))
		l.Position =
			UDim2.fromScale(((i - 1) % lcols) / lcols, ((i - 1) // lcols) / (GUI_LABELS / lcols))
		l.Parent = gui
		labels[i] = l
	end
	gui.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
	return { gui = gui, frames = frames, labels = labels }
end

const function keys(): { { pos: Vector3, look: Vector3 } }
	const r = ROOM * 0.55
	const out = {}
	for i = 0, 8 do
		const a = i / 8 * math.pi * 2
		const height = if i % 2 == 0 then 45 else 20
		table.insert(out, {
			pos = Vector3.new(math.cos(a) * r, height, math.sin(a) * r),
			look = Vector3.new(0, 5, 0),
		})
	end
	return out
end

const function buildAsync(_variant: string, run: Types.Run): Types.Built
	const rng = Random.new(run.seed + 3)
	const pace = Build.pacer(200)
	const root = Instance.new("Folder")
	root.Name = "StyxEffects"
	Build.floor(
		Vector3.new(ROOM + 40, 1, ROOM + 40),
		CFrame.new(0, -0.5, 0),
		Color3.fromRGB(120, 120, 128),
		Enum.Material.Concrete,
		root
	)
	for _ = 1, PILLARS do
		const h = rng:NextNumber(3, 18)
		Build.part({
			size = Vector3.new(rng:NextNumber(1, 4), h, rng:NextNumber(1, 4)),
			cframe = CFrame.new(
				rng:NextNumber(-ROOM / 2, ROOM / 2),
				h / 2,
				rng:NextNumber(-ROOM / 2, ROOM / 2)
			),
			color = Build.color(rng, 0.5, 1),
			parent = root,
		})
		pace()
	end
	const movers, lightCount = lights(rng, root)
	emitters(rng, root)
	root.Parent = Workspace
	const gui = heavyGui()

	const moverParts: { BasePart } = {}
	const moverCFrames: { CFrame } = {}
	for i, m in movers do
		moverParts[i] = m.part
		moverCFrames[i] = m.part.CFrame
	end
	local frame = 0
	return {
		keys = keys(),
		update = function(t: number)
			frame += 1
			for i, m in movers do
				const a = m.phase + t * m.speed
				moverCFrames[i] = CFrame.new(
					m.center + Vector3.new(math.cos(a) * m.radius, 0, math.sin(a) * m.radius)
				)
			end
			Workspace:BulkMoveTo(moverParts, moverCFrames, Enum.BulkMoveMode.FireCFrameChanged)
			for i, f in gui.frames do
				f.BackgroundColor3 = Color3.fromHSV((i * 0.013 + t * 0.2) % 1, 0.8, 1)
			end
			for i, l in gui.labels do
				l.Text = tostring((frame + i) % 10000)
			end
		end,
		destroy = function()
			gui.gui:Destroy()
			root:Destroy()
		end,
		info = {
			parts = PILLARS + lightCount + EMITTERS + 1,
			point_lights = POINT_LIGHTS,
			spot_lights = SPOT_LIGHTS,
			moving_lights = #movers,
			emitters = EMITTERS,
			gui_frames = GUI_FRAMES,
			gui_labels = GUI_LABELS,
		},
		shadows = true,
		clockTime = 0,
	}
end

const scene: Types.RenderScene = {
	variants = { "default" },
	buildAsync = buildAsync,
}

return scene
