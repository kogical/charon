--!strict
-- Something to look at while the Luau microbenchmarks run: a Luau-logo statue on a plinth in
-- the lobby, a board showing which benchmark is running, and a slow camera orbit. It is a few
-- parts and one SurfaceGui updated once per benchmark, so it adds almost nothing to the
-- measured work.
const RunService = game:GetService("RunService")
const Workspace = game:GetService("Workspace")

const CENTER = Vector3.new(0, 0, 3985)
const ORBIT_RADIUS = 44
const ORBIT_HEIGHT = 12
const ORBIT_PERIOD_S = 24
const BIND_NAME = "StyxStatueCamera"
const GROUP_TITLES: { [string]: string } = {
	alloc = "Allocation & GC",
	sched = "Coroutines & task scheduler",
	bridge = "Engine bridge (Instance & math APIs)",
	compute = "Pure compute",
}

export type Statue = {
	show: (group: string, name: string, index: number, total: number, last: string?) -> (),
	destroy: () -> (),
}

const Statue = {}

const function block(
	size: Vector3,
	cframe: CFrame,
	color: Color3,
	material: Enum.Material,
	parent: Instance
): Part
	const p = Instance.new("Part")
	p.Anchored = true
	p.CanCollide = false
	p.Size = size
	p.CFrame = cframe
	p.Color = color
	p.Material = material
	p.TopSurface = Enum.SurfaceType.Smooth
	p.BottomSurface = Enum.SurfaceType.Smooth
	p.Parent = parent
	return p
end

const function textLine(parent: Instance, size: number, bold: boolean, order: number): TextLabel
	const l = Instance.new("TextLabel")
	l.BackgroundTransparency = 1
	l.Size = UDim2.new(1, 0, 0, size + 8)
	l.FontFace = Font.fromEnum(if bold then Enum.Font.BuilderSansBold else Enum.Font.BuilderSans)
	l.TextSize = size
	l.TextColor3 = Color3.fromRGB(236, 238, 244)
	l.TextXAlignment = Enum.TextXAlignment.Left
	l.LayoutOrder = order
	l.Text = ""
	l.Parent = parent
	return l
end

function Statue.build(): Statue
	const root = Instance.new("Folder")
	root.Name = "StyxStatue"
	const stone = Color3.fromRGB(170, 172, 180)
	const plinth = CFrame.new(CENTER + Vector3.new(0, 2, 0))
	block(Vector3.new(16, 4, 10), plinth, stone, Enum.Material.Marble, root)
	block(
		Vector3.new(18, 1, 12),
		CFrame.new(CENTER + Vector3.new(0, 0.5, 0)),
		stone,
		Enum.Material.Marble,
		root
	)

	-- The logo: a tilted square with a small square notch at its top-right corner.
	const tilt = CFrame.new(CENTER + Vector3.new(0, 12, 0)) * CFrame.Angles(0, 0, math.rad(-16))
	block(
		Vector3.new(14, 14, 2.5),
		tilt,
		Color3.fromRGB(0, 82, 204),
		Enum.Material.SmoothPlastic,
		root
	)
	block(
		Vector3.new(3.6, 3.6, 2.7),
		tilt * CFrame.new(4.2, 4.2, 0),
		Color3.fromRGB(110, 200, 255),
		Enum.Material.Neon,
		root
	)

	-- Board beside the statue with the running benchmark.
	const board = block(
		Vector3.new(26, 11, 0.4),
		CFrame.new(CENTER + Vector3.new(22, 6.5, 3)) * CFrame.Angles(0, math.rad(-20), 0),
		Color3.fromRGB(24, 27, 36),
		Enum.Material.SmoothPlastic,
		root
	)
	const gui = Instance.new("SurfaceGui")
	-- The camera orbits on the +Z side, which is the Back face.
	gui.Face = Enum.NormalId.Back
	gui.SizingMode = Enum.SurfaceGuiSizingMode.PixelsPerStud
	gui.PixelsPerStud = 28
	gui.LightInfluence = 0
	const pad = Instance.new("UIPadding")
	pad.PaddingLeft = UDim.new(0, 28)
	pad.PaddingTop = UDim.new(0, 24)
	pad.Parent = gui
	const list = Instance.new("UIListLayout")
	list.SortOrder = Enum.SortOrder.LayoutOrder
	list.Padding = UDim.new(0, 6)
	list.Parent = gui
	const title = textLine(gui, 44, true, 1)
	title.Text = "Luau microbenchmarks"
	const kind = textLine(gui, 34, false, 2)
	kind.TextColor3 = Color3.fromRGB(110, 200, 255)
	const current = textLine(gui, 56, true, 3)
	const progress = textLine(gui, 34, false, 4)
	progress.TextColor3 = Color3.fromRGB(150, 156, 172)
	const last = textLine(gui, 30, false, 5)
	last.TextColor3 = Color3.fromRGB(110, 200, 255)
	gui.Parent = board
	root.Parent = Workspace

	const camera = Workspace.CurrentCamera
	camera.CameraType = Enum.CameraType.Scriptable
	const start = os.clock()
	const focus = CENTER + Vector3.new(10, 8, 0)
	RunService:BindToRenderStep(BIND_NAME, Enum.RenderPriority.Camera.Value + 1, function()
		-- A half orbit back and forth, so the front of the statue and the board stay in view.
		const a = math.sin((os.clock() - start) / ORBIT_PERIOD_S * math.pi * 2) * math.rad(50)
		const pos = focus
			+ Vector3.new(math.sin(a) * ORBIT_RADIUS, ORBIT_HEIGHT, math.cos(a) * ORBIT_RADIUS)
		camera.CFrame = CFrame.lookAt(pos, focus)
	end)

	return {
		show = function(
			group: string,
			name: string,
			index: number,
			total: number,
			lastText: string?
		)
			kind.Text = GROUP_TITLES[group] or group
			current.Text = name
			progress.Text = `{index} of {total}`
			last.Text = lastText or ""
		end,
		destroy = function()
			RunService:UnbindFromRenderStep(BIND_NAME)
			root:Destroy()
		end,
	}
end

return Statue
