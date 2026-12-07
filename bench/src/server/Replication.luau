--!strict
-- Server side of the `replication` scene. For `stream`, the client's "start" builds a world of
-- server-owned instances and drives every major replication path at a fixed tick rate from a
-- seeded generator, until "stop" (or a safety timeout). For the burst variants, "start"
-- prepares the burst and each "burst" sends it at once: a model of parts parented in one step
-- (`parts`, removed again on "clear") or a volley of reliable events (`events`). Nothing runs
-- between scenes.
const CollectionService = game:GetService("CollectionService")
const Players = game:GetService("Players")
const ReplicatedStorage = game:GetService("ReplicatedStorage")
const RunService = game:GetService("RunService")
const Workspace = game:GetService("Workspace")

const Shared = require("@game/ReplicatedStorage/Shared/Replication")

type Session = {
	player: Player,
	tier: Shared.Tier,
	rng: Random,
	world: Folder,
	pool: { Part },
	holders: { Configuration },
	physics: { Part },
	churn: { Part },
	tagged: { { part: Part, tag: string } },
	payload: buffer,
	heartbeat: RBXScriptConnection,
	timeout: thread,
	-- Totals reported back with "stopped".
	ticks: number,
	reliableSent: number,
	unreliableSent: number,
	propertyWrites: number,
	attributeWrites: number,
	tagChanges: number,
	spawned: number,
}

const TICK_S = 1 / Shared.TICK_HZ
-- Ticks a slow server frame may catch up on; beyond this the schedule slips instead.
const MAX_CATCH_UP = 3
const GRID_SPACING = 6
const NAME_LETTERS = "abcdefghijklmnopqrstuvwxyz"
const MATERIALS = { Enum.Material.SmoothPlastic, Enum.Material.Metal, Enum.Material.Wood }

-- A burst variant's session: the template it clones, and the burst currently in the world.
type BurstSession = {
	player: Player,
	variant: string,
	burst: Shared.Burst,
	rng: Random,
	world: Folder,
	template: Model?,
	current: Instance?,
	sent: number,
	timeout: thread,
}

const Replication = {}

local control: RemoteEvent = nil :: any
local stream: RemoteEvent = nil :: any
local fast: UnreliableRemoteEvent = nil :: any
const sessions: { [Player]: Session } = {}
const burstSessions: { [Player]: BurstSession } = {}

const function word(rng: Random, length: number): string
	const out = table.create(length) :: { string }
	for i = 1, length do
		const k = rng:NextInteger(1, #NAME_LETTERS)
		out[i] = string.sub(NAME_LETTERS, k, k)
	end
	return table.concat(out)
end

const function anchoredPart(at: Vector3, size: Vector3, parent: Instance): Part
	const p = Instance.new("Part")
	p.Anchored = true
	p.CanCollide = false
	p.CanTouch = false
	p.CanQuery = false
	p.CastShadow = false
	p.Size = size
	p.CFrame = CFrame.new(at)
	p.Parent = parent
	return p
end

const function gridPosition(index: number, columns: number): Vector3
	const col = (index - 1) % columns
	const row = (index - 1) // columns
	return Shared.ORIGIN + Vector3.new(col * GRID_SPACING, 0, row * GRID_SPACING)
end

-- A walled box of unanchored, server-owned balls next to the pool.
const function buildPhysics(tier: Shared.Tier, rng: Random, world: Folder): { Part }
	const center = Shared.ORIGIN + Vector3.new(-80, -20, 0)
	const box = Instance.new("Folder")
	box.Name = "PhysicsBox"
	box.Parent = world
	const function wall(size: Vector3, offset: Vector3)
		const w = anchoredPart(center + offset, size, box)
		w.CanCollide = true
		w.Transparency = 0.5
	end
	wall(Vector3.new(40, 2, 40), Vector3.new(0, -1, 0))
	wall(Vector3.new(2, 30, 40), Vector3.new(-21, 15, 0))
	wall(Vector3.new(2, 30, 40), Vector3.new(21, 15, 0))
	wall(Vector3.new(40, 30, 2), Vector3.new(0, 15, -21))
	wall(Vector3.new(40, 30, 2), Vector3.new(0, 15, 21))
	const parts: { Part } = {}
	for i = 1, tier.physicsParts do
		const p = Instance.new("Part")
		p.Shape = Enum.PartType.Ball
		p.Size = Vector3.one * 2
		p.CastShadow = false
		p.Position = center
			+ Vector3.new(rng:NextNumber(-16, 16), 4 + (i % 8) * 3, rng:NextNumber(-16, 16))
		p.Parent = box
		parts[i] = p
	end
	return parts
end

const function buildWorld(
	tier: Shared.Tier,
	rng: Random
): (Folder, { Part }, { Configuration }, { Part })
	const world = Instance.new("Folder")
	world.Name = Shared.WORLD_FOLDER
	const poolFolder = Instance.new("Folder")
	poolFolder.Name = "Pool"
	poolFolder.Parent = world
	const columns = math.ceil(math.sqrt(tier.parts))
	const pool = table.create(tier.parts) :: { Part }
	for i = 1, tier.parts do
		const p = anchoredPart(gridPosition(i, columns), Vector3.one * 2, poolFolder)
		p.Name = string.format("P%04d", i)
		p.Material = MATERIALS[rng:NextInteger(1, #MATERIALS)]
		pool[i] = p
	end
	const holderFolder = Instance.new("Folder")
	holderFolder.Name = "Holders"
	holderFolder.Parent = world
	const holders = table.create(tier.attributeHolders) :: { Configuration }
	for i = 1, tier.attributeHolders do
		const h = Instance.new("Configuration")
		h.Name = string.format("H%03d", i)
		h.Parent = holderFolder
		holders[i] = h
	end
	const churnFolder = Instance.new("Folder")
	churnFolder.Name = "Churn"
	churnFolder.Parent = world
	const physics = buildPhysics(tier, rng, world)
	return world, pool, holders, physics
end

const function setProperties(s: Session, tick: number)
	const tier = s.tier
	const rng = s.rng
	const pool = s.pool
	const n = #pool
	const base = tick * tier.cframesPerTick
	for i = 1, tier.cframesPerTick do
		const p = pool[(base + i) % n + 1]
		const home = gridPosition((base + i) % n + 1, math.ceil(math.sqrt(n)))
		p.CFrame = CFrame.new(home + Vector3.new(0, rng:NextNumber(-1, 1), 0))
			* CFrame.Angles(0, rng:NextNumber(0, math.pi * 2), 0)
	end
	for _ = 1, tier.colorsPerTick do
		pool[rng:NextInteger(1, n)].Color = Color3.fromHSV(rng:NextNumber(), 0.6, 0.9)
	end
	for _ = 1, tier.sizesPerTick do
		pool[rng:NextInteger(1, n)].Size =
			Vector3.new(rng:NextNumber(1, 3), rng:NextNumber(1, 3), rng:NextNumber(1, 3))
	end
	for _ = 1, tier.transparenciesPerTick do
		pool[rng:NextInteger(1, n)].Transparency = rng:NextNumber(0, 0.8)
	end
	s.propertyWrites += tier.cframesPerTick + tier.colorsPerTick + tier.sizesPerTick + tier.transparenciesPerTick
end

const function churn(s: Session)
	const parent = s.world:FindFirstChild("Churn") :: Folder
	const rng = s.rng
	for _ = 1, s.tier.spawnsPerTick do
		s.spawned += 1
		const p = anchoredPart(
			Shared.ORIGIN + Vector3.new(rng:NextNumber(-40, 0), 20, rng:NextNumber(0, 60)),
			Vector3.new(rng:NextNumber(1, 3), rng:NextNumber(1, 3), rng:NextNumber(1, 3)),
			parent
		)
		p.Name = `C{s.spawned}`
		p:SetAttribute("born", s.ticks)
		table.insert(s.churn, p)
	end
	const keep = s.tier.spawnsPerTick * Shared.CHURN_LIFETIME_TICKS
	while #s.churn > keep do
		const oldest = table.remove(s.churn, 1)
		if oldest then
			oldest:Destroy()
		end
	end
end

-- Mixed attribute types, as game state usually is.
const function setAttributes(s: Session)
	const rng = s.rng
	for _ = 1, s.tier.attributesPerTick do
		const h = s.holders[rng:NextInteger(1, #s.holders)]
		const slot = rng:NextInteger(1, 4)
		const kind = rng:NextInteger(1, 5)
		if kind == 1 then
			h:SetAttribute(`n{slot}`, rng:NextNumber(-1e4, 1e4))
		elseif kind == 2 then
			h:SetAttribute(`s{slot}`, word(rng, rng:NextInteger(4, 24)))
		elseif kind == 3 then
			h:SetAttribute(`b{slot}`, rng:NextNumber() < 0.5)
		elseif kind == 4 then
			h:SetAttribute(
				`v{slot}`,
				Vector3.new(
					rng:NextNumber(-100, 100),
					rng:NextNumber(-100, 100),
					rng:NextNumber(-100, 100)
				)
			)
		else
			h:SetAttribute(
				`c{slot}`,
				Color3.new(rng:NextNumber(), rng:NextNumber(), rng:NextNumber())
			)
		end
	end
	s.attributeWrites += s.tier.attributesPerTick
end

const function churnTags(s: Session)
	const rng = s.rng
	for _ = 1, s.tier.tagsPerTick do
		const part = s.pool[rng:NextInteger(1, #s.pool)]
		const tag = Shared.TAGS[rng:NextInteger(1, #Shared.TAGS)]
		if not part:HasTag(tag) then
			part:AddTag(tag)
			table.insert(s.tagged, { part = part, tag = tag })
			s.tagChanges += 1
		end
	end
	const keep = s.tier.tagsPerTick * Shared.CHURN_LIFETIME_TICKS
	while #s.tagged > keep do
		const oldest = table.remove(s.tagged, 1)
		if oldest then
			CollectionService:RemoveTag(oldest.part, oldest.tag)
			s.tagChanges += 1
		end
	end
end

-- Reliable traffic: a small mixed message per tick, and every BURST_EVERY_TICKS a burst
-- cycling through a table of records, a long string and a buffer.
const function sendReliable(s: Session, tick: number)
	const rng = s.rng
	for _ = 1, s.tier.reliablePerTick do
		s.reliableSent += 1
		stream:FireClient(s.player, "tick", s.reliableSent, {
			at = Vector3.new(
				rng:NextNumber(-100, 100),
				rng:NextNumber(0, 50),
				rng:NextNumber(-100, 100)
			),
			name = word(rng, 12),
			values = { rng:NextNumber(), rng:NextNumber(), rng:NextNumber(), rng:NextNumber() },
			flag = rng:NextNumber() < 0.5,
		})
	end
	if tick % Shared.BURST_EVERY_TICKS ~= 0 then
		return
	end
	for b = 1, s.tier.burstSize do
		s.reliableSent += 1
		const kind = (tick // Shared.BURST_EVERY_TICKS + b) % 3
		if kind == 0 then
			const records = table.create(32)
			for i = 1, 32 do
				records[i] = {
					id = rng:NextInteger(1, 1e6),
					name = word(rng, 8),
					pos = Vector3.new(rng:NextNumber(), rng:NextNumber(), rng:NextNumber()),
					alive = rng:NextNumber() < 0.5,
				}
			end
			stream:FireClient(s.player, "records", s.reliableSent, records)
		elseif kind == 1 then
			stream:FireClient(s.player, "text", s.reliableSent, word(rng, 1024))
		else
			const blob = buffer.create(1024)
			for i = 0, 1023, 4 do
				buffer.writeu32(blob, i, rng:NextInteger(0, 0xFFFFFFFF))
			end
			stream:FireClient(s.player, "blob", s.reliableSent, blob)
		end
	end
end

const function applyImpulses(s: Session)
	const rng = s.rng
	for _ = 1, s.tier.impulsesPerTick do
		const p = s.physics[rng:NextInteger(1, #s.physics)]
		p:ApplyImpulse(
			Vector3.new(rng:NextNumber(-30, 30), rng:NextNumber(20, 60), rng:NextNumber(-30, 30))
				* p.AssemblyMass
		)
	end
end

const function step(s: Session)
	s.ticks += 1
	setProperties(s, s.ticks)
	churn(s)
	setAttributes(s)
	churnTags(s)
	sendReliable(s, s.ticks)
	applyImpulses(s)
end

-- The unreliable payload: a sequence number and the server clock in the header, then seeded
-- bytes (incompressible, so its size on the wire is close to unreliableBytes).
const function sendUnreliable(s: Session)
	s.unreliableSent += 1
	buffer.writeu32(s.payload, 0, s.unreliableSent)
	buffer.writef64(s.payload, 4, os.clock())
	fast:FireClient(s.player, s.payload)
end

const function stopBursts(player: Player): boolean
	const b = burstSessions[player]
	if not b then
		return false
	end
	burstSessions[player] = nil
	if coroutine.running() ~= b.timeout then
		task.cancel(b.timeout)
	end
	b.world:Destroy()
	if b.template then
		b.template:Destroy()
	end
	if player.Parent then
		control:FireClient(player, "stopped", { bursts = b.sent })
	end
	return true
end

const function stop(player: Player)
	if stopBursts(player) then
		return
	end
	const s = sessions[player]
	if not s then
		return
	end
	sessions[player] = nil
	s.heartbeat:Disconnect()
	if coroutine.running() ~= s.timeout then
		task.cancel(s.timeout)
	end
	s.world:Destroy()
	if player.Parent then
		control:FireClient(player, "stopped", {
			ticks = s.ticks,
			reliable_sent = s.reliableSent,
			unreliable_sent = s.unreliableSent,
			property_writes = s.propertyWrites,
			attribute_writes = s.attributeWrites,
			tag_changes = s.tagChanges,
			spawned = s.spawned,
		})
	end
end

-- The `parts` burst's template: seeded parts in a grid, with attributes and tags on some, kept
-- out of the DataModel until cloned so building it costs nothing at burst time.
const function buildTemplate(burst: Shared.Burst, rng: Random): Model
	const model = Instance.new("Model")
	const columns = math.ceil(math.sqrt(burst.parts))
	for i = 1, burst.parts do
		const p = Instance.new("Part")
		p.Anchored = true
		p.CanCollide = false
		p.CanTouch = false
		p.CanQuery = false
		p.CastShadow = false
		p.Size = Vector3.new(rng:NextNumber(1, 3), rng:NextNumber(1, 3), rng:NextNumber(1, 3))
		p.CFrame = CFrame.new(gridPosition(i, columns) + Vector3.new(0, 40, 0))
			* CFrame.Angles(0, rng:NextNumber(0, math.pi * 2), 0)
		p.Color = Color3.fromHSV(rng:NextNumber(), 0.6, 0.9)
		p.Material = MATERIALS[rng:NextInteger(1, #MATERIALS)]
		p.Name = string.format("B%04d", i)
		if i % burst.attributeEvery == 0 then
			p:SetAttribute("hp", rng:NextInteger(1, 100))
			p:SetAttribute("owner", word(rng, 8))
			p:SetAttribute(
				"spawn",
				Vector3.new(rng:NextNumber(), rng:NextNumber(), rng:NextNumber())
			)
		end
		if i % burst.tagEvery == 0 then
			p:AddTag(Shared.TAGS[rng:NextInteger(1, #Shared.TAGS)])
		end
		p.Parent = model
	end
	model:SetAttribute("parts", burst.parts)
	return model
end

const function startBursts(player: Player, variant: string, seed: number, durationS: number)
	const burst = Shared.BURSTS[variant]
	const rng = Random.new(seed)
	const world = Instance.new("Folder")
	world.Name = Shared.WORLD_FOLDER
	world.Parent = Workspace
	const b: BurstSession = {
		player = player,
		variant = variant,
		burst = burst,
		rng = rng,
		world = world,
		template = if burst.parts > 0 then buildTemplate(burst, rng) else nil,
		current = nil,
		sent = 0,
		timeout = nil :: any,
	}
	b.timeout = task.delay(
		math.min(durationS, Shared.MAX_DURATION_S) + Shared.SAFETY_MARGIN_S,
		function()
			warn(`[Styx] replication for {player.Name} ran past its duration; stopping`)
			stop(player)
		end
	)
	burstSessions[player] = b
	print(`[Styx] replication {variant} ready for {player.Name} (seed {seed}, {durationS} s)`)
	control:FireClient(player, "started", {
		variant = variant,
		burst_parts = burst.parts,
		burst_events = burst.events,
		records_per_event = burst.records,
	})
end

-- Send one burst. Every event carries its burst number, index and the burst's event count, so
-- the client knows when all of it has arrived.
const function sendBurst(player: Player, variant: string, id: number)
	const b = burstSessions[player]
	-- A request for another variant's session is a stale one from the previous scene.
	if not b or b.variant ~= variant then
		return
	end
	b.sent += 1
	if b.template then
		if b.current then
			b.current:Destroy()
		end
		const model = b.template:Clone()
		model.Name = `Burst{id}`
		model:SetAttribute("burst", id)
		model.Parent = b.world
		b.current = model
	else
		const rng = b.rng
		for i = 1, b.burst.events do
			const records = table.create(b.burst.records)
			for r = 1, b.burst.records do
				records[r] = {
					id = rng:NextInteger(1, 1e6),
					name = word(rng, 8),
					pos = Vector3.new(rng:NextNumber(), rng:NextNumber(), rng:NextNumber()),
					alive = rng:NextNumber() < 0.5,
				}
			end
			stream:FireClient(player, "burst", id, { i = i, n = b.burst.events, records = records })
		end
	end
	-- Lets the client tell "the server never sent it" apart from "it never arrived".
	control:FireClient(player, "sent", { id = id })
end

const function clearBurst(player: Player)
	const b = burstSessions[player]
	if b and b.current then
		b.current:Destroy()
		b.current = nil
	end
	if b then
		control:FireClient(player, "cleared", b.sent)
	end
end

const function start(player: Player, variant: string, seed: number, durationS: number)
	stop(player)
	if Shared.BURSTS[variant] then
		startBursts(player, variant, seed, durationS)
		return
	end
	const tier = Shared.TIERS[variant]
	const rng = Random.new(seed)
	const world, pool, holders, physics = buildWorld(tier, rng)
	world.Parent = Workspace
	-- Server-owned (only possible once in Workspace), so their motion replicates to the client
	-- as physics data.
	for _, p in physics do
		p:SetNetworkOwner(nil)
	end
	const payload = buffer.create(tier.unreliableBytes)
	for i = Shared.UNRELIABLE_HEADER, tier.unreliableBytes - 1 do
		buffer.writeu8(payload, i, rng:NextInteger(0, 255))
	end
	local tickAcc = 0
	-- Unreliable packets are paced by elapsed time (packets due since `fastStart`), not by an
	-- accumulator, so frame jitter on the server doesn't lower the rate.
	local fastStart = os.clock()
	local fastBase = 0
	const s: Session = {
		player = player,
		tier = tier,
		rng = rng,
		world = world,
		pool = pool,
		holders = holders,
		physics = physics,
		churn = {},
		tagged = {},
		payload = payload,
		heartbeat = nil :: any,
		timeout = nil :: any,
		ticks = 0,
		reliableSent = 0,
		unreliableSent = 0,
		propertyWrites = 0,
		attributeWrites = 0,
		tagChanges = 0,
		spawned = 0,
	}
	s.heartbeat = RunService.Heartbeat:Connect(function(dt)
		tickAcc = math.min(tickAcc + dt, TICK_S * MAX_CATCH_UP)
		while tickAcc >= TICK_S do
			tickAcc -= TICK_S
			step(s)
		end
		const due = fastBase + math.floor((os.clock() - fastStart) * tier.unreliableHz)
		if due - s.unreliableSent > MAX_CATCH_UP then
			-- Too far behind (a long server stall): let the schedule slip.
			fastBase = s.unreliableSent - math.floor((os.clock() - fastStart) * tier.unreliableHz)
		end
		for _ = 1, math.min(due - s.unreliableSent, 2) do
			sendUnreliable(s)
		end
	end)
	s.timeout = task.delay(
		math.min(durationS, Shared.MAX_DURATION_S) + Shared.SAFETY_MARGIN_S,
		function()
			warn(`[Styx] replication for {player.Name} ran past its duration; stopping`)
			stop(player)
		end
	)
	sessions[player] = s
	print(`[Styx] replication {variant} started for {player.Name} (seed {seed}, {durationS} s)`)
	control:FireClient(player, "started", {
		variant = variant,
		pool_parts = #pool,
		attribute_holders = #holders,
		physics_parts = #physics,
	})
end

const function onControl(
	player: Player,
	command: unknown,
	variant: unknown,
	seed: unknown,
	durationS: unknown
)
	if command == "stop" then
		stop(player)
	elseif
		command == "burst"
		and typeof(variant) == "string"
		and typeof(seed) == "number"
		and seed == seed
	then
		-- The client numbers its bursts (the `seed` slot carries the number).
		sendBurst(player, variant, seed)
	elseif command == "clear" then
		clearBurst(player)
	elseif
		command == "start"
		and typeof(variant) == "string"
		and (Shared.TIERS[variant] ~= nil or Shared.BURSTS[variant] ~= nil)
		and typeof(seed) == "number"
		and seed == seed
		and typeof(durationS) == "number"
		and durationS > 0
	then
		start(player, variant, math.floor(seed), durationS)
	else
		warn(`[Styx] ignored replication control from {player.Name}: {tostring(command)}`)
	end
end

function Replication.init()
	const folder = Instance.new("Folder")
	folder.Name = Shared.REMOTES_FOLDER
	control = Instance.new("RemoteEvent")
	control.Name = Shared.CONTROL
	control.Parent = folder
	stream = Instance.new("RemoteEvent")
	stream.Name = Shared.STREAM
	stream.Parent = folder
	fast = Instance.new("UnreliableRemoteEvent")
	fast.Name = Shared.FAST
	fast.Parent = folder
	folder.Parent = ReplicatedStorage
	control.OnServerEvent:Connect(onControl)
	Players.PlayerRemoving:Connect(stop)
end

return Replication
