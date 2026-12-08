--!strict
-- Styx server: hands launchData to the client, builds the pool of unique CSG unions the scenes
-- clone, and drives the `replication` scene's traffic while the client asks for it. Every other
-- scene runs on the client, so no other scene content is replicated.
const Players = game:GetService("Players")
const ReplicatedStorage = game:GetService("ReplicatedStorage")
const ServerStorage = game:GetService("ServerStorage")

const Config = require("@game/ReplicatedStorage/Shared/Config")
const Replication = require("@self/Replication")

const SHAPES = { Enum.PartType.Block, Enum.PartType.Ball, Enum.PartType.Cylinder }
-- Unions started per frame; each SubtractAsync/UnionAsync yields, so they run in parallel.
const BATCH = 200

const function part(rng: Random, parent: Instance, maxOffset: number): BasePart
	const p = Instance.new("Part")
	p.Shape = SHAPES[rng:NextInteger(1, #SHAPES)]
	p.Size = Vector3.new(rng:NextNumber(2, 5), rng:NextNumber(2, 5), rng:NextNumber(2, 5))
	p.Anchored = true
	p.CFrame = CFrame.new(
		rng:NextNumber(-maxOffset, maxOffset),
		rng:NextNumber(-maxOffset, maxOffset),
		rng:NextNumber(-maxOffset, maxOffset)
	) * CFrame.Angles(rng:NextNumber(0, 6), rng:NextNumber(0, 6), 0)
	p.Parent = parent
	return p
end

-- A pool of unique unions, `Unique0001` … in ReplicatedStorage.StyxTemplates. Roblox batches
-- parts that share a mesh, so the scenes use these (each a distinct mesh, one draw call each)
-- to load a client with draw calls like a real game's imported meshes. CSG keeps the count the
-- same on every client; EditableMesh is capped by a per-device memory budget.
const function buildUniquePool(count: number): Folder
	const folder = Instance.new("Folder")
	folder.Name = Config.POOL_FOLDER
	-- CSG needs its inputs in the DataModel.
	const scratch = Instance.new("Folder")
	scratch.Name = "StyxCsgScratch"
	scratch.Parent = ServerStorage
	const rng = Random.new(Config.SEED)
	const results: { BasePart? } = {}
	local pending = count
	local failed = 0
	const started = os.clock()
	for i = 1, count do
		const base = part(rng, scratch, 0)
		const others = { part(rng, scratch, 2) }
		if rng:NextNumber() < 0.5 then
			table.insert(others, part(rng, scratch, 2))
		end
		const subtract = rng:NextNumber() < 0.6
		task.spawn(function()
			-- A subtraction that removes everything succeeds with no result.
			const ok, result = pcall(function(): BasePart?
				if subtract then
					return base:SubtractAsync(others)
				end
				return base:UnionAsync(others)
			end)
			if ok and result then
				result.Name = string.format("Unique%04d", i)
				result.Anchored = true
				results[i] = result
			else
				failed += 1
			end
			base:Destroy()
			for _, other in others do
				other:Destroy()
			end
			pending -= 1
		end)
		if i % BATCH == 0 then
			task.wait()
		end
	end
	while pending > 0 do
		task.wait()
	end
	scratch:Destroy()
	-- Parent in index order so a client can count them as they arrive.
	local made = 0
	for i = 1, count do
		const r = results[i]
		if r then
			made += 1
			r.Name = string.format("Unique%04d", made)
			r.Parent = folder
		end
	end
	if failed > 0 then
		warn(`[Styx] {failed} of {count} unions failed`)
	end
	print(`[Styx] built {made} unique unions in {math.floor((os.clock() - started) * 1000)} ms`)
	folder:SetAttribute(Config.POOL_COUNT_ATTRIBUTE, made)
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

Replication.init()
Players.PlayerAdded:Connect(onPlayerAdded)
for _, player in Players:GetPlayers() do
	onPlayerAdded(player)
end
buildUniquePool(Config.POOL_SIZE).Parent = ReplicatedStorage
