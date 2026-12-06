--!strict
-- Styx server: hands launchData to the client and builds the CSG templates the geometry scene
-- clones. Everything else runs on the client, so no scene content is replicated.
const Players = game:GetService("Players")
const ReplicatedStorage = game:GetService("ReplicatedStorage")
const ServerStorage = game:GetService("ServerStorage")

const Config = require("@game/ReplicatedStorage/Shared/Config")

const TEMPLATE_FOLDER = "StyxTemplates"

const function part(shape: Enum.PartType, size: Vector3, offset: Vector3): BasePart
	const p = Instance.new("Part")
	p.Shape = shape
	p.Size = size
	p.Anchored = true
	p.CFrame = CFrame.new(offset)
	return p
end

-- Union templates: CSG runs on the server (it is not available to every client), and the
-- resulting UnionOperations replicate with their geometry.
const function buildUnionTemplates(): Folder
	const folder = Instance.new("Folder")
	folder.Name = TEMPLATE_FOLDER
	-- CSG needs its inputs in the DataModel.
	const scratch = Instance.new("Folder")
	scratch.Name = "StyxCsgScratch"
	scratch.Parent = ServerStorage
	const recipes: { { base: BasePart, others: { BasePart }, subtract: boolean } } = {
		{
			base = part(Enum.PartType.Block, Vector3.new(4, 4, 4), Vector3.zero),
			others = { part(Enum.PartType.Ball, Vector3.new(5, 5, 5), Vector3.new(1, 1, 1)) },
			subtract = true,
		},
		{
			base = part(Enum.PartType.Cylinder, Vector3.new(6, 3, 3), Vector3.zero),
			others = { part(Enum.PartType.Block, Vector3.new(2, 5, 2), Vector3.zero) },
			subtract = false,
		},
		{
			base = part(Enum.PartType.Block, Vector3.new(5, 3, 5), Vector3.zero),
			others = {
				part(Enum.PartType.Cylinder, Vector3.new(6, 2, 2), Vector3.zero),
				part(Enum.PartType.Block, Vector3.new(1, 4, 6), Vector3.zero),
			},
			subtract = true,
		},
		{
			base = part(Enum.PartType.Ball, Vector3.new(4, 4, 4), Vector3.zero),
			others = { part(Enum.PartType.Wedge, Vector3.new(3, 3, 3), Vector3.new(0, 1.5, 0)) },
			subtract = false,
		},
	}
	for _, recipe in recipes do
		recipe.base.Parent = scratch
		for _, other in recipe.others do
			other.Parent = scratch
		end
	end
	for i, recipe in recipes do
		const ok, result = pcall(function(): BasePart
			if recipe.subtract then
				return recipe.base:SubtractAsync(recipe.others)
			end
			return recipe.base:UnionAsync(recipe.others)
		end)
		if ok then
			result.Name = `Union{i}`
			result.Parent = folder
		else
			warn(`[Styx] CSG template {i} failed: {result}`)
		end
		recipe.base:Destroy()
		for _, other in recipe.others do
			other:Destroy()
		end
	end
	scratch:Destroy()
	return folder
end

const function onPlayerAdded(player: Player)
	const joinData = player:GetJoinData()
	const raw = joinData.LaunchData or ""
	-- Validate here too so a malformed launchData shows up in the server log.
	const launch = Config.parseLaunch(raw)
	print(
		`[Styx] {player.Name} joined: mode={launch.mode} scenes={table.concat(launch.scenes, ",")}`
	)
	player:SetAttribute(Config.LAUNCH_ATTRIBUTE, raw)
end

Players.PlayerAdded:Connect(onPlayerAdded)
for _, player in Players:GetPlayers() do
	onPlayerAdded(player)
end
buildUnionTemplates().Parent = ReplicatedStorage
