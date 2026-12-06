--!strict
-- The pool of unique meshes the server builds (CSG unions, see the server script).
--
-- Roblox batches parts that share a mesh and material: thousands of plain parts can render in a
-- few dozen draw calls. A real game is full of distinct imported meshes, each needing its own
-- draw call, so the scenes clone unique meshes from this pool to load a client like one.
const ReplicatedStorage = game:GetService("ReplicatedStorage")

const Config = require("@game/ReplicatedStorage/Shared/Config")

const TIMEOUT_S = 60

const Meshes = {}

-- The first `count` unique meshes (fewer if the server built fewer), in a fixed order. Waits for
-- the pool to replicate.
function Meshes.poolAsync(count: number): { BasePart }
	const folder = ReplicatedStorage:WaitForChild(Config.POOL_FOLDER, TIMEOUT_S)
	if not folder then
		warn("[Styx] unique mesh pool missing; scenes use no unique meshes")
		return {}
	end
	const built = folder:GetAttribute(Config.POOL_COUNT_ATTRIBUTE)
	const want = math.min(count, if typeof(built) == "number" then built else 0)
	const deadline = os.clock() + TIMEOUT_S
	const out: { BasePart } = {}
	for i = 1, want do
		const name = string.format("Unique%04d", i)
		local child = folder:FindFirstChild(name)
		while not child and os.clock() < deadline do
			task.wait()
			child = folder:FindFirstChild(name)
		end
		if not child or not child:IsA("BasePart") then
			warn(`[Styx] unique mesh pool incomplete at {i - 1} of {want}`)
			break
		end
		table.insert(out, child)
	end
	return out
end

return Meshes
