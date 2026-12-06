--!strict
-- Procedural one-off meshes built with EditableMesh, so no mesh asset is uploaded.
--
-- Roblox batches parts that share a mesh and material: thousands of plain parts can render in a
-- few dozen draw calls. A real game is full of distinct imported meshes, each needing its own
-- draw call, so the scenes add meshes that are each unique to keep draw-call counts closer to a
-- real place's.
--
-- The editable memory budget is small for growable meshes (a Studio client fits about 8), but
-- fixed-size copies are cheap. So one growable lathe is built, copied fixed-size, each copy is
-- reshaped with seeded noise (positions only, so the topology is shared), and the MeshParts are
-- created in parallel (CreateMeshPartAsync yields about a frame each).
const AssetService = game:GetService("AssetService")

const SIDES = 10
const RINGS = 4

const Meshes = {}

-- A unit lathe: RINGS rings of SIDES vertices between y = -1 and 1, with a cap vertex at each end.
const function baseLathe(): EditableMesh?
	const mesh = AssetService:CreateEditableMesh()
	if not mesh then
		return nil
	end
	const top = mesh:AddVertex(Vector3.new(0, 1, 0))
	const bottom = mesh:AddVertex(Vector3.new(0, -1, 0))
	const grid: { { number } } = {}
	for r = 1, RINGS do
		const y = -1 + 2 * r / (RINGS + 1)
		const ring: { number } = {}
		for s = 1, SIDES do
			const a = (s - 1) / SIDES * math.pi * 2
			ring[s] = mesh:AddVertex(Vector3.new(math.cos(a), y, math.sin(a)))
		end
		grid[r] = ring
	end
	for s = 1, SIDES do
		const n = s % SIDES + 1
		mesh:AddTriangle(bottom, grid[1][s], grid[1][n])
		mesh:AddTriangle(top, grid[RINGS][n], grid[RINGS][s])
		for r = 1, RINGS - 1 do
			const lo, hi = grid[r], grid[r + 1]
			mesh:AddTriangle(hi[s], lo[n], lo[s])
			mesh:AddTriangle(lo[n], hi[s], hi[n])
		end
	end
	return mesh
end

-- Reshape a copy: a random radius profile along y plus position-based noise. Depends only on
-- vertex positions and `rng`, so the result doesn't depend on vertex order.
const function reshape(mesh: EditableMesh, rng: Random)
	const width = rng:NextNumber(0.45, 0.8)
	const bulge = rng:NextNumber(-0.35, 0.35)
	const freq = rng:NextNumber(1, 3.5)
	const phase = rng:NextNumber(0, math.pi * 2)
	const rough = rng:NextNumber(0.05, 0.3)
	const ox = rng:NextNumber(0, 1000)
	const oz = rng:NextNumber(0, 1000)
	for _, v in mesh:GetVertices() do
		const p = mesh:GetPosition(v)
		const profile = width + bulge * math.sin(p.Y * freq + phase)
		const n = math.noise(p.X * 1.7 + ox, p.Y * 1.7, p.Z * 1.7 + oz) * rough
		const k = math.max(0.1, profile + n)
		mesh:SetPosition(v, Vector3.new(p.X * k, p.Y, p.Z * k))
	end
end

-- Up to `count` MeshParts, each with its own unique mesh, in a deterministic order. Fewer (or
-- none) when EditableMesh is unavailable: the experience's "Allow Mesh / Image APIs" setting
-- is off, or the device's editable memory budget runs out.
function Meshes.uniqueAsync(rng: Random, count: number): { MeshPart }
	const base = baseLathe()
	if not base then
		warn("[Styx] EditableMesh unavailable; scenes use fewer unique meshes")
		return {}
	end
	const copies: { EditableMesh } = {}
	for i = 1, count do
		const ok, copy = pcall(function(): EditableMesh?
			return AssetService:CreateEditableMeshAsync(
				Content.fromObject(base),
				{ FixedSize = true }
			)
		end)
		if not ok or not copy then
			warn(`[Styx] editable memory budget reached after {i - 1} unique meshes`)
			break
		end
		reshape(copy, rng)
		copies[i] = copy
	end
	base:Destroy()

	const parts: { MeshPart? } = {}
	local pending = #copies
	const done = Instance.new("BindableEvent")
	for i, copy in copies do
		task.spawn(function()
			const ok, part = pcall(function(): MeshPart
				return AssetService:CreateMeshPartAsync(Content.fromObject(copy))
			end)
			parts[i] = if ok then part else nil
			pending -= 1
			if pending == 0 then
				done:Fire()
			end
		end)
	end
	if pending > 0 then
		done.Event:Wait()
	end
	done:Destroy()
	const out: { MeshPart } = {}
	for i = 1, #copies do
		const p = parts[i]
		if p then
			table.insert(out, p)
		end
	end
	return out
end

-- Fallback "mesh" when EditableMesh is unavailable: a SpecialMesh sphere (these batch).
function Meshes.sphere(): Part
	const p = Instance.new("Part")
	const m = Instance.new("SpecialMesh")
	m.MeshType = Enum.MeshType.Sphere
	m.Parent = p
	return p
end

return Meshes
