--!strict
-- "town": a dense city block in the spirit of popular roleplay maps. Buildings with lit
-- windows, streetlights with shadows, walking humanoid NPCs and driving cars, under Future
-- lighting. Sized to load a client roughly like a busy roleplay server does.
const Workspace = game:GetService("Workspace")

const Build = require("../Build")
const Meshes = require("../Meshes")
const Types = require("./Types")

-- Even, so a street runs along z = 0 for the camera's street-level run.
const BLOCKS = 8
const BLOCK = 64
const STREET = 24
const CELL = BLOCK + STREET
const EXTENT = BLOCKS / 2 * CELL
const FLOOR_HEIGHT = 10
const NPC_COUNT = 1000
const CAR_COUNT = 160
const CAR_SPEED = { 20, 45 }
const WINDOW_MATERIALS = { Enum.Material.Glass, Enum.Material.SmoothPlastic }
-- Materials batch separately, so a varied palette costs draw calls the way a real map does.
const WALL_MATERIALS = {
	Enum.Material.Concrete,
	Enum.Material.Brick,
	Enum.Material.Plaster,
	Enum.Material.Marble,
	Enum.Material.Granite,
	Enum.Material.WoodPlanks,
	Enum.Material.Sandstone,
	Enum.Material.Limestone,
	Enum.Material.Cobblestone,
	Enum.Material.Pavement,
}
const PROP_MATERIALS = {
	Enum.Material.Slate,
	Enum.Material.Basalt,
	Enum.Material.Metal,
	Enum.Material.CorrodedMetal,
	Enum.Material.Wood,
	Enum.Material.SmoothPlastic,
}
-- Unique-mesh props (planters, bollards, sculptures) on each block's kerb: every one is a
-- distinct mesh, so each needs its own draw call like the imported meshes of a real map.
const PROP_OFFSETS = {
	Vector3.new(31, 0, -15),
	Vector3.new(-31, 0, 15),
	Vector3.new(15, 0, 31),
	Vector3.new(-15, 0, -31),
}
const PROP_LABEL_EVERY = 8

type Car = {
	parts: { BasePart },
	offsets: { CFrame },
	axis: "x" | "z",
	line: number,
	dir: number,
	phase: number,
	speed: number,
}

-- Street centre lines (both axes use the same coordinates); index 1..BLOCKS+1.
const function streetLine(k: number): number
	return (k - 1 - BLOCKS / 2) * CELL
end

const function blockCenter(i: number): number
	return (i - 1 - (BLOCKS - 1) / 2) * CELL
end

const function building(rng: Random, center: Vector3, footprint: number, parent: Instance): number
	const floors = rng:NextInteger(3, 14)
	const height = floors * FLOOR_HEIGHT
	const wallColor = Build.color(rng, 0.35, 0.85)
	Build.part({
		size = Vector3.new(footprint, height, footprint),
		cframe = CFrame.new(center + Vector3.new(0, height / 2, 0)),
		color = wallColor,
		material = WALL_MATERIALS[rng:NextInteger(1, #WALL_MATERIALS)],
		parent = parent,
	})
	local parts = 1
	const half = footprint / 2 + 0.1
	for floor = 1, floors do
		const y = center.Y + (floor - 0.5) * FLOOR_HEIGHT
		for side = 0, 3 do
			const lit = rng:NextNumber() < 0.25
			const angle = side * math.pi / 2
			const cf = CFrame.new(center.X, y, center.Z)
				* CFrame.Angles(0, angle, 0)
				* CFrame.new(0, 0, half)
			Build.part({
				size = Vector3.new(footprint - 3, 4, 0.2),
				cframe = cf,
				color = if lit then Color3.fromRGB(255, 226, 160) else Color3.fromRGB(40, 60, 84),
				material = if lit
					then Enum.Material.Neon
					else WINDOW_MATERIALS[rng:NextInteger(1, 2)],
				parent = parent,
			})
			parts += 1
		end
	end
	-- Roof clutter: an AC unit and sometimes an antenna.
	Build.part({
		size = Vector3.new(6, 3, 4),
		cframe = CFrame.new(
			center + Vector3.new(rng:NextNumber(-6, 6), height + 1.5, rng:NextNumber(-6, 6))
		),
		color = Color3.fromRGB(170, 170, 175),
		material = Enum.Material.DiamondPlate,
		parent = parent,
	})
	parts += 1
	if rng:NextNumber() < 0.4 then
		Build.part({
			size = Vector3.new(0.4, 12, 0.4),
			cframe = CFrame.new(center + Vector3.new(0, height + 6, 0)),
			color = Color3.fromRGB(80, 80, 80),
			material = Enum.Material.Metal,
			parent = parent,
		})
		parts += 1
	end
	return parts
end

const function streetLight(rng: Random, at: Vector3, spot: boolean, parent: Instance)
	Build.part({
		size = Vector3.new(14, 0.6, 0.6),
		cframe = CFrame.new(at + Vector3.new(0, 7, 0)) * CFrame.Angles(0, 0, math.pi / 2),
		shape = Enum.PartType.Cylinder,
		color = Color3.fromRGB(60, 62, 66),
		material = Enum.Material.Metal,
		parent = parent,
	})
	const head = Build.part({
		size = Vector3.new(1.6, 0.8, 1.6),
		cframe = CFrame.new(at + Vector3.new(0, 14.2, 0)),
		color = Color3.fromRGB(255, 240, 200),
		material = Enum.Material.Neon,
		parent = parent,
	})
	head.CastShadow = false
	const light: Light = if spot then Instance.new("SpotLight") else Instance.new("PointLight")
	light.Shadows = true
	light.Brightness = 1.5 + rng:NextNumber() * 0.5
	light.Color = Color3.fromRGB(255, 236, 200)
	if light:IsA("SpotLight") then
		light.Face = Enum.NormalId.Bottom
		light.Angle = 70
		light.Range = 28
	elseif light:IsA("PointLight") then
		light.Range = 24
	end
	light.Parent = head
	Build.label(head, if spot then "shadowed spot light" else "shadowed point light", 2, 70)
end

const function tree(rng: Random, at: Vector3, parent: Instance)
	const h = rng:NextNumber(6, 10)
	Build.part({
		size = Vector3.new(h, 1, 1),
		cframe = CFrame.new(at + Vector3.new(0, h / 2, 0)) * CFrame.Angles(0, 0, math.pi / 2),
		shape = Enum.PartType.Cylinder,
		color = Color3.fromRGB(105, 74, 48),
		material = Enum.Material.Wood,
		parent = parent,
	})
	const r = rng:NextNumber(5, 8)
	Build.part({
		size = Vector3.new(r, r, r),
		cframe = CFrame.new(at + Vector3.new(0, h + r * 0.3, 0)),
		shape = Enum.PartType.Ball,
		color = Color3.fromRGB(56, 120 + rng:NextInteger(0, 50), 60),
		material = Enum.Material.Grass,
		parent = parent,
	})
end

-- A simple humanoid: welded block body parts on a root part, walking with Humanoid:MoveTo.
const function npc(rng: Random, at: Vector3, parent: Instance): Humanoid
	const model = Instance.new("Model")
	model.Name = "Npc"
	const root = Instance.new("Part")
	root.Name = "HumanoidRootPart"
	root.Size = Vector3.new(2, 2, 1)
	root.Transparency = 1
	root.CanCollide = false
	root.CFrame = CFrame.new(at + Vector3.new(0, 3, 0))
	root.Parent = model
	model.PrimaryPart = root
	const shirt = Build.color(rng)
	const skin = Color3.fromRGB(234, 184, 146):Lerp(Color3.fromRGB(110, 70, 50), rng:NextNumber())
	const pants = Build.color(rng, 0.1, 0.5)
	const limbs: { { name: string, size: Vector3, offset: Vector3, color: Color3 } } = {
		{ name = "Torso", size = Vector3.new(2, 2, 1), offset = Vector3.zero, color = shirt },
		{
			name = "Head",
			size = Vector3.new(1.2, 1.2, 1.2),
			offset = Vector3.new(0, 1.6, 0),
			color = skin,
		},
		{
			name = "LeftArm",
			size = Vector3.new(1, 2, 1),
			offset = Vector3.new(-1.5, 0, 0),
			color = shirt,
		},
		{
			name = "RightArm",
			size = Vector3.new(1, 2, 1),
			offset = Vector3.new(1.5, 0, 0),
			color = shirt,
		},
		{
			name = "LeftLeg",
			size = Vector3.new(1, 2, 1),
			offset = Vector3.new(-0.5, -2, 0),
			color = pants,
		},
		{
			name = "RightLeg",
			size = Vector3.new(1, 2, 1),
			offset = Vector3.new(0.5, -2, 0),
			color = pants,
		},
	}
	for _, limb in limbs do
		const p = Instance.new("Part")
		p.Name = limb.name
		p.Size = limb.size
		p.Color = limb.color
		p.Material = Enum.Material.SmoothPlastic
		p.CanCollide = false
		p.Massless = true
		p.CFrame = root.CFrame * CFrame.new(limb.offset)
		const weld = Instance.new("WeldConstraint")
		weld.Part0 = root
		weld.Part1 = p
		weld.Parent = p
		p.Parent = model
	end
	const humanoid = Instance.new("Humanoid")
	humanoid.RigType = Enum.HumanoidRigType.R15
	humanoid.HipHeight = 2
	humanoid.RequiresNeck = false
	humanoid.BreakJointsOnDeath = false
	humanoid.WalkSpeed = rng:NextNumber(6, 12)
	humanoid.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
	humanoid.HealthDisplayType = Enum.HumanoidHealthDisplayType.AlwaysOff
	humanoid.Parent = model
	Build.label(root, "humanoid", 3.5, 90)
	model.Parent = parent
	return humanoid
end

const function car(rng: Random, parent: Instance): Car
	const body = Build.color(rng, 0.15, 0.95)
	const specs: {
		{
			size: Vector3,
			offset: Vector3,
			color: Color3,
			material: Enum.Material,
			shape: Enum.PartType?,
		}
	} =
		{
			{
				size = Vector3.new(10, 2.2, 5),
				offset = Vector3.new(0, 1.9, 0),
				color = body,
				material = Enum.Material.SmoothPlastic,
			},
			{
				size = Vector3.new(5, 2, 4.6),
				offset = Vector3.new(-0.5, 4, 0),
				color = Color3.fromRGB(30, 40, 50),
				material = Enum.Material.Glass,
			},
			{
				size = Vector3.new(1, 2.2, 2.2),
				offset = Vector3.new(3.2, 1.1, 2.4),
				color = Color3.new(0.1, 0.1, 0.1),
				material = Enum.Material.Rubber,
				shape = Enum.PartType.Cylinder,
			},
			{
				size = Vector3.new(1, 2.2, 2.2),
				offset = Vector3.new(-3.2, 1.1, 2.4),
				color = Color3.new(0.1, 0.1, 0.1),
				material = Enum.Material.Rubber,
				shape = Enum.PartType.Cylinder,
			},
			{
				size = Vector3.new(1, 2.2, 2.2),
				offset = Vector3.new(3.2, 1.1, -2.4),
				color = Color3.new(0.1, 0.1, 0.1),
				material = Enum.Material.Rubber,
				shape = Enum.PartType.Cylinder,
			},
			{
				size = Vector3.new(1, 2.2, 2.2),
				offset = Vector3.new(-3.2, 1.1, -2.4),
				color = Color3.new(0.1, 0.1, 0.1),
				material = Enum.Material.Rubber,
				shape = Enum.PartType.Cylinder,
			},
			{
				size = Vector3.new(0.3, 0.8, 1.2),
				offset = Vector3.new(5.1, 2.2, 1.6),
				color = Color3.fromRGB(255, 250, 220),
				material = Enum.Material.Neon,
			},
			{
				size = Vector3.new(0.3, 0.8, 1.2),
				offset = Vector3.new(5.1, 2.2, -1.6),
				color = Color3.fromRGB(255, 250, 220),
				material = Enum.Material.Neon,
			},
		}
	const parts: { BasePart } = {}
	const offsets: { CFrame } = {}
	for i, s in specs do
		const rot = if s.shape == Enum.PartType.Cylinder
			then CFrame.Angles(0, math.pi / 2, 0)
			else CFrame.identity
		const p = Build.part({
			size = s.size,
			cframe = CFrame.new(0, -100, 0),
			color = s.color,
			material = s.material,
			shape = s.shape,
			parent = parent,
		})
		parts[i] = p
		offsets[i] = CFrame.new(s.offset) * rot
	end
	Build.label(parts[1], "moving object", 4, 120)
	const axis: "x" | "z" = if rng:NextNumber() < 0.5 then "x" else "z"
	const dir = if rng:NextNumber() < 0.5 then 1 else -1
	-- Drive on the right-hand lane of a random street.
	const line = streetLine(rng:NextInteger(1, BLOCKS + 1))
		+ dir * 5 * (if axis == "x" then 1 else -1)
	return {
		parts = parts,
		offsets = offsets,
		axis = axis,
		line = line,
		dir = dir,
		phase = rng:NextNumber(0, 2 * EXTENT),
		speed = rng:NextNumber(CAR_SPEED[1], CAR_SPEED[2]),
	}
end

const function carCFrame(c: Car, t: number): CFrame
	const span = 2 * EXTENT
	const along = ((c.phase + c.speed * t) % span) - EXTENT
	const s = along * c.dir
	if c.axis == "x" then
		return CFrame.new(s, 1, c.line) * CFrame.Angles(0, if c.dir > 0 then 0 else math.pi, 0)
	end
	return CFrame.new(c.line, 1, s)
		* CFrame.Angles(0, if c.dir > 0 then -math.pi / 2 else math.pi / 2, 0)
end

const function prop(rng: Random, p: BasePart, at: Vector3, index: number, parent: Instance)
	const h = rng:NextNumber(2, 4.5)
	const w = rng:NextNumber(1.6, 3)
	p.Anchored = true
	p.CanCollide = false
	p.CanTouch = false
	p.CanQuery = false
	p.Size = Vector3.new(w, h, w)
	p.CFrame = CFrame.new(at + Vector3.new(0, h / 2, 0)) * CFrame.Angles(0, rng:NextNumber(0, 6), 0)
	p.Color = Build.color(rng, 0.3, 0.9)
	p.Material = PROP_MATERIALS[rng:NextInteger(1, #PROP_MATERIALS)]
	p.Parent = parent
	if index % PROP_LABEL_EVERY == 1 then
		Build.label(p, "unique mesh", 3, 70)
	end
end

const function sidewalkRing(center: Vector3): { Vector3 }
	const r = BLOCK / 2 - 2.5
	return {
		center + Vector3.new(-r, 0, -r),
		center + Vector3.new(r, 0, -r),
		center + Vector3.new(r, 0, r),
		center + Vector3.new(-r, 0, r),
	}
end

const function walk(rng: Random, humanoid: Humanoid, ring: { Vector3 }, start: number)
	local index = start
	local dirStep = if rng:NextNumber() < 0.5 then 1 else -1
	humanoid.MoveToFinished:Connect(function()
		if rng:NextNumber() < 0.15 then
			dirStep = -dirStep
		end
		index = (index - 1 + dirStep) % #ring + 1
		humanoid:MoveTo(ring[index])
	end)
	humanoid:MoveTo(ring[index])
end

-- High keys stay above the tallest building (14 floors + antenna, ~155 studs) and the camera
-- only drops to street level outside the city, so it never cuts through a block. The street run
-- follows the centre street (z = 0).
const function keys(): { { pos: Vector3, look: Vector3 } }
	const e = EXTENT
	return {
		{ pos = Vector3.new(-e - 150, 220, -e - 150), look = Vector3.zero },
		{ pos = Vector3.new(-e - 60, 170, 0), look = Vector3.new(0, 20, 0) },
		{ pos = Vector3.new(-e - 20, 12, 0), look = Vector3.new(0, 8, 0) },
		{ pos = Vector3.new(-e * 0.4, 8, 0), look = Vector3.new(0, 8, 0) },
		{ pos = Vector3.new(e * 0.3, 8, 0), look = Vector3.new(e, 10, 0) },
		{ pos = Vector3.new(e + 30, 30, 0), look = Vector3.new(e + 100, 40, 0) },
		{ pos = Vector3.new(e + 120, 180, e * 0.5), look = Vector3.zero },
		{ pos = Vector3.new(0, 200, e + 150), look = Vector3.zero },
		{ pos = Vector3.new(-e - 100, 190, e * 0.6), look = Vector3.zero },
	}
end

const function buildAsync(_variant: string, run: Types.Run): Types.Built
	const rng = Random.new(run.seed + 1)
	const pace = Build.pacer(400)
	const root = Instance.new("Folder")
	root.Name = "StyxTown"
	const size = 2 * EXTENT + STREET
	Build.floor(
		Vector3.new(size, 1, size),
		CFrame.new(0, -0.5, 0),
		Color3.fromRGB(46, 48, 52),
		Enum.Material.Asphalt,
		root
	)
	local parts = 1
	local lights = 0
	local props = 0
	const propMeshes = Meshes.poolAsync(BLOCKS * BLOCKS * #PROP_OFFSETS)
	-- Own generator, so the layout is the same however many unique meshes there are.
	const propRng = Random.new(run.seed + 22)
	const rings: { { Vector3 } } = {}
	for bx = 1, BLOCKS do
		for bz = 1, BLOCKS do
			const center = Vector3.new(blockCenter(bx), 1, blockCenter(bz))
			Build.floor(
				Vector3.new(BLOCK, 1, BLOCK),
				CFrame.new(center.X, 0.5, center.Z),
				Color3.fromRGB(150, 150, 150),
				Enum.Material.Concrete,
				root
			)
			parts += 1
			for qx = -1, 1, 2 do
				for qz = -1, 1, 2 do
					parts += building(rng, center + Vector3.new(qx * 15, 0, qz * 15), 24, root)
					pace()
				end
			end
			for _, offset in
				{
					Vector3.new(29.5, 0, 0),
					Vector3.new(-29.5, 0, 0),
					Vector3.new(0, 0, 29.5),
					Vector3.new(0, 0, -29.5),
				}
			do
				tree(rng, center + offset, root)
				parts += 2
			end
			table.insert(rings, sidewalkRing(center))
			for _, offset in PROP_OFFSETS do
				const mesh = propMeshes[props + 1]
				if mesh then
					props += 1
					prop(propRng, mesh:Clone(), center + offset, props, root)
				end
			end
		end
	end
	-- One light per street segment, at the segment midpoint on the kerb; every third is a spot.
	for k = 1, BLOCKS + 1 do
		for j = 1, BLOCKS do
			const line = streetLine(k)
			const mid = blockCenter(j)
			streetLight(rng, Vector3.new(mid, 1, line + STREET / 2 + 1), lights % 3 == 0, root)
			lights += 1
			streetLight(rng, Vector3.new(line + STREET / 2 + 1, 1, mid), lights % 3 == 0, root)
			lights += 1
			parts += 4
			pace()
		end
	end
	const cars: { Car } = {}
	for i = 1, CAR_COUNT do
		cars[i] = car(rng, root)
		parts += 8
	end
	const humanoids: { Humanoid } = {}
	root.Parent = Workspace
	-- NPCs are added after the folder is in the Workspace so their humanoids start simulating.
	for i = 1, NPC_COUNT do
		const ring = rings[rng:NextInteger(1, #rings)]
		const start = rng:NextInteger(1, #ring)
		const h = npc(rng, ring[start], root)
		humanoids[i] = h
		walk(rng, h, ring, start % #ring + 1)
		pace()
	end

	const allParts: { BasePart } = {}
	const cframes: { CFrame } = {}
	for _, c in cars do
		for _, p in c.parts do
			table.insert(allParts, p)
			table.insert(cframes, CFrame.identity)
		end
	end
	return {
		keys = keys(),
		update = function(t: number)
			local n = 0
			for _, c in cars do
				const base = carCFrame(c, t)
				for _, offset in c.offsets do
					n += 1
					cframes[n] = base * offset
				end
			end
			Workspace:BulkMoveTo(allParts, cframes, Enum.BulkMoveMode.FireCFrameChanged)
		end,
		destroy = function()
			root:Destroy()
		end,
		info = {
			parts = parts,
			unique_meshes = props,
			lights = lights,
			npcs = NPC_COUNT,
			cars = CAR_COUNT,
		},
		shadows = true,
		clockTime = 16,
		spawn = CFrame.new(0, 4, 0),
	}
end

const scene: Types.RenderScene = {
	variants = { "default" },
	buildAsync = buildAsync,
}

return scene
