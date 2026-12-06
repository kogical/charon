--!strict
-- "geometry": raw part throughput at 10k / 50k / 200k anchored parts (plain and material-
-- textured), with MeshParts cloned from 100 / 250 / 500 unique meshes, CSG unions, a stack of
-- transparent panes for overdraw, and terrain.
const ReplicatedStorage = game:GetService("ReplicatedStorage")
const Workspace = game:GetService("Workspace")

const Build = require("../Build")
const Meshes = require("../Meshes")
const Types = require("./Types")

const TIERS: { [string]: number } = { ["10k"] = 10_000, ["50k"] = 50_000, ["200k"] = 200_000 }
const PARTS_PER_COLUMN = 10
const SPACING = 8
const MESH_SHARE = 0.03
-- Distinct meshes the MeshParts are cloned from. Clones of one mesh batch together, so this,
-- not the MeshPart count, is what adds draw calls (see Meshes.luau).
-- Sized for roughly 300 / 1000 / 3000 scene draw calls, about what busy real games reach.
const UNIQUE_MESHES: { [string]: number } = { ["10k"] = 200, ["50k"] = 700, ["200k"] = 2300 }
const UNION_SHARE = 0.02
const TEXTURED_SHARE = 0.3
const OVERDRAW_PANES = 48
-- Caption one in this many meshes and unions (all of them would be thousands of billboards).
const LABEL_EVERY = 40
const TERRAIN_CELL = 16
const MATERIALS = {
	Enum.Material.Brick,
	Enum.Material.WoodPlanks,
	Enum.Material.Granite,
	Enum.Material.Cobblestone,
	Enum.Material.DiamondPlate,
	Enum.Material.Fabric,
	Enum.Material.Marble,
	Enum.Material.CorrodedMetal,
	Enum.Material.Slate,
	Enum.Material.Pebble,
}

const function terrainAsync(half: number, rng: Random): boolean
	const terrain = Workspace.Terrain
	const ox = rng:NextNumber(0, 100)
	const oz = rng:NextNumber(0, 100)
	const ok, err = pcall(function()
		const pace = Build.pacer(200)
		for x = -half, half, TERRAIN_CELL do
			for z = -half, half, TERRAIN_CELL do
				const n = math.noise(x / 180 + ox, z / 180 + oz)
				const h = 8 + (n + 0.5) * 24
				const material = if h > 26 then Enum.Material.Rock else Enum.Material.Grass
				terrain:FillBlock(
					CFrame.new(x, h / 2 - 6, z),
					Vector3.new(TERRAIN_CELL, h, TERRAIN_CELL),
					material
				)
				pace()
			end
		end
	end)
	if not ok then
		warn(`[Styx] terrain fill failed: {err}`)
	end
	return ok
end

const function keys(half: number): { { pos: Vector3, look: Vector3 } }
	const h = half
	return {
		{ pos = Vector3.new(-h - 80, 160, -h - 80), look = Vector3.new(0, 20, 0) },
		{ pos = Vector3.new(-h * 0.6, 70, -h * 0.6), look = Vector3.new(0, 30, 0) },
		{ pos = Vector3.new(-h * 0.2, 50, -h * 0.1), look = Vector3.new(h * 0.2, 40, h * 0.1) },
		-- Straight through the pane stack at the centre.
		{ pos = Vector3.new(-30, 70, 0), look = Vector3.new(30, 70, 0) },
		{ pos = Vector3.new(h * 0.3, 70, 0), look = Vector3.new(h * 0.6, 40, h * 0.2) },
		{ pos = Vector3.new(h * 0.8, 120, h * 0.6), look = Vector3.zero },
		{ pos = Vector3.new(0, 260, h + 120), look = Vector3.zero },
	}
end

const function buildAsync(variant: string, run: Types.Run): Types.Built
	const count = TIERS[variant] or TIERS["10k"]
	const rng = Random.new(run.seed + 2)
	const pace = Build.pacer(2000)
	const root = Instance.new("Folder")
	root.Name = "StyxGeometry"

	const unionFolder = ReplicatedStorage:WaitForChild("StyxTemplates", 10)
	const unions: { BasePart } = {}
	if unionFolder then
		for _, child in unionFolder:GetChildren() do
			if child:IsA("BasePart") then
				table.insert(unions, child)
			end
		end
	end
	-- Own generator, so the layout is the same whether or not EditableMesh is available.
	const meshTemplates: { BasePart } = Meshes.uniqueAsync(
		Random.new(run.seed + 20),
		UNIQUE_MESHES[variant] or UNIQUE_MESHES["10k"]
	) :: { any }
	const meshKind = if #meshTemplates > 0 then "editable_mesh" else "special_mesh"
	if #meshTemplates == 0 then
		table.insert(meshTemplates, Meshes.sphere())
	end

	const columns = math.ceil(count / PARTS_PER_COLUMN)
	const side = math.ceil(math.sqrt(columns))
	const half = side * SPACING / 2
	local plain, textured, meshes, unionCount = 0, 0, 0, 0
	local placed = 0
	for c = 0, columns - 1 do
		const gx = c % side
		const gz = c // side
		const base =
			Vector3.new(gx * SPACING - half + SPACING / 2, 0, gz * SPACING - half + SPACING / 2)
		local y = 0
		for _ = 1, PARTS_PER_COLUMN do
			if placed >= count then
				break
			end
			placed += 1
			const size =
				Vector3.new(rng:NextNumber(2, 6), rng:NextNumber(1, 5), rng:NextNumber(2, 6))
			const cf = CFrame.new(base + Vector3.new(0, y + size.Y / 2, 0))
				* CFrame.Angles(0, rng:NextNumber(0, math.pi), 0)
			y += size.Y
			const roll = rng:NextNumber()
			local p: BasePart
			if roll < MESH_SHARE then
				-- Round-robin, so every unique mesh is on screen somewhere.
				p = meshTemplates[meshes % #meshTemplates + 1]:Clone()
				meshes += 1
				if meshes % LABEL_EVERY == 1 then
					Build.label(
						p,
						if meshKind == "editable_mesh" then "mesh (EditableMesh)" else "mesh",
						3,
						80
					)
				end
			elseif roll < MESH_SHARE + UNION_SHARE and #unions > 0 then
				p = unions[rng:NextInteger(1, #unions)]:Clone()
				unionCount += 1
				if unionCount % LABEL_EVERY == 1 then
					Build.label(p, "union (CSG)", 3, 80)
				end
			else
				p = Instance.new("Part")
				if rng:NextNumber() < TEXTURED_SHARE then
					p.Material = MATERIALS[rng:NextInteger(1, #MATERIALS)]
					textured += 1
				else
					p.Material = Enum.Material.SmoothPlastic
					plain += 1
				end
			end
			p.Anchored = true
			p.CanCollide = false
			p.CanTouch = false
			p.CanQuery = false
			p.Size = size
			p.CFrame = cf
			p.Color = Build.color(rng)
			p.Parent = root
			pace()
		end
	end
	-- Overdraw test: 48 big half-transparent panes, one stud apart, that the camera flies
	-- straight through. Looking through the stack shades each pixel up to 48 times, which
	-- measures fill rate and transparency sorting rather than part count.
	for i = 1, OVERDRAW_PANES do
		const pane = Build.part({
			size = Vector3.new(0.2, 60, 60),
			cframe = CFrame.new(-24 + i, 70, 0),
			color = Color3.fromHSV(i / OVERDRAW_PANES, 0.6, 1),
			transparency = 0.6,
			parent = root,
		})
		if i == 1 then
			Build.label(pane, `overdraw: {OVERDRAW_PANES} transparent panes`, 34, 300)
		end
	end
	root.Parent = Workspace
	const terrainOk = terrainAsync(half + 64, rng)
	const terrainMark = Build.part({
		size = Vector3.one,
		cframe = CFrame.new(-half - 40, 30, -half - 40),
		transparency = 1,
		parent = root,
	})
	Build.label(terrainMark, "terrain", 4, 400)
	for _, m in meshTemplates do
		m:Destroy()
	end
	return {
		keys = keys(half),
		destroy = function()
			root:Destroy()
			Workspace.Terrain:Clear()
		end,
		info = {
			parts = placed,
			plain = plain,
			textured = textured,
			meshes = meshes,
			mesh_kind = meshKind,
			unions = unionCount,
			overdraw_panes = OVERDRAW_PANES,
			terrain = terrainOk,
		},
		shadows = false,
	}
end

const scene: Types.RenderScene = {
	variants = { "10k", "50k", "200k" },
	buildAsync = buildAsync,
}

return scene
