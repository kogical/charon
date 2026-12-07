--!strict
-- "replication": what heavy server-to-client replication costs the client. It is not a ping
-- or network-latency test (those depend on the server region and the ISP): it measures frame
-- rate and frame-time spikes while the client deserializes packets, applies DataModel changes
-- and dispatches signals and remote events under sustained traffic. Ping is recorded as
-- context only.
--
-- The server drives the traffic (see server/Replication.luau and shared/Replication.luau) only
-- between this scene's "start" and "stop", so other scenes see none of it. The replicated
-- world is far behind the camera, and the camera orbits the lobby statue as in `luau`, so the
-- GPU does almost nothing and frame time reflects the replication work. The client listens
-- like a game would: Changed on the replicated parts, AttributeChanged on the holders, tag
-- signals, and handlers that decode every remote payload.
const CollectionService = game:GetService("CollectionService")
const Players = game:GetService("Players")
const ReplicatedStorage = game:GetService("ReplicatedStorage")
const Stats = game:GetService("Stats")
const Workspace = game:GetService("Workspace")

const Shared = require("@game/ReplicatedStorage/Shared/Replication")
const Statue = require("./Statue")
const Types = require("./Types")

type Counters = {
	reliableEvents: number,
	reliableBytes: number,
	unreliableEvents: number,
	unreliableBytes: number,
	instancesAdded: number,
	instancesRemoved: number,
	propertyChanges: number,
	attributeChanges: number,
	tagChanges: number,
}

-- Unreliable sequence numbers seen since `reset`, for loss and reordering.
type SeqTracker = {
	seen: { [number]: boolean },
	unique: number,
	min: number,
	max: number,
	outOfOrder: number,
}

type NetSample = { recv: number, send: number, physRecv: number, physSend: number, ping: number }

const START_TIMEOUT_S = 15
const STOP_TIMEOUT_S = 10
const BOARD_INTERVAL_S = 0.5

-- Decoding keeps the values live so the handlers do real work.
local sink = 0

const function newCounters(): Counters
	return {
		reliableEvents = 0,
		reliableBytes = 0,
		unreliableEvents = 0,
		unreliableBytes = 0,
		instancesAdded = 0,
		instancesRemoved = 0,
		propertyChanges = 0,
		attributeChanges = 0,
		tagChanges = 0,
	}
end

const function newTracker(): SeqTracker
	return { seen = {}, unique = 0, min = math.huge, max = -math.huge, outOfOrder = 0 }
end

const function track(t: SeqTracker, seq: number)
	if t.seen[seq] then
		return
	end
	t.seen[seq] = true
	t.unique += 1
	if seq < t.max then
		t.outOfOrder += 1
	end
	t.min = math.min(t.min, seq)
	t.max = math.max(t.max, seq)
end

-- Loss and reordering as percentages of the packets the server sent in the tracked range.
const function lossPct(t: SeqTracker): (number, number)
	if t.unique == 0 then
		return 0, 0
	end
	const expected = t.max - t.min + 1
	return (expected - t.unique) / expected * 100, t.outOfOrder / t.unique * 100
end

const function diff(now: Counters, before: Counters): Counters
	const out = newCounters()
	for k, v in now :: { [string]: number } do
		(out :: { [string]: number })[k] = v - (before :: { [string]: number })[k]
	end
	return out
end

const function sampleNet(): NetSample?
	const ok, sample = pcall(function(): NetSample
		return {
			recv = Stats.DataReceiveKbps,
			send = Stats.DataSendKbps,
			physRecv = Stats.PhysicsReceiveKbps,
			physSend = Stats.PhysicsSendKbps,
			ping = Players.LocalPlayer:GetNetworkPing() * 1000,
		}
	end)
	return if ok then sample else nil
end

const function decodeBuffer(b: buffer): number
	local acc = 0
	for i = 0, buffer.len(b) - 4, 4 do
		acc += buffer.readu32(b, i)
	end
	return acc
end

-- Decode a reliable message like a game handler would; returns its approximate payload bytes.
const function decodeReliable(kind: unknown, payload: unknown): number
	if kind == "tick" and typeof(payload) == "table" then
		-- Type boundary: shape written by server/Replication.luau sendReliable.
		const m = payload :: { at: Vector3, name: string, values: { number }, flag: boolean }
		sink += m.at.X + m.at.Y + m.at.Z + #m.name
		for _, v in m.values do
			sink += v
		end
		return 12 + #m.name + 8 * #m.values + 1
	elseif kind == "records" and typeof(payload) == "table" then
		-- Type boundary: shape written by server/Replication.luau sendReliable.
		const records = payload :: { { id: number, name: string, pos: Vector3, alive: boolean } }
		local bytes = 0
		for _, r in records do
			sink += r.id + r.pos.Magnitude + (if r.alive then 1 else 0)
			bytes += 8 + #r.name + 12 + 1
		end
		return bytes
	elseif kind == "text" and typeof(payload) == "string" then
		sink += #payload
		return #payload
	elseif kind == "blob" and typeof(payload) == "buffer" then
		sink += decodeBuffer(payload)
		return buffer.len(payload)
	end
	return 0
end

const function waitForChildAsync(parent: Instance, name: string, timeoutS: number): Instance?
	return parent:WaitForChild(name, timeoutS)
end

const function round1(v: number): number
	return math.floor(v * 10 + 0.5) / 10
end

const function buildAsync(variant: string, run: Types.Run): Types.Built
	const tier = Shared.TIERS[variant]
	const info: { [string]: unknown } = { tier = variant, tick_hz = Shared.TICK_HZ }
	const statue = Statue.build("Replication")
	statue.show(`{variant} tier`, "starting server traffic…", "", nil)

	const remotes = waitForChildAsync(ReplicatedStorage, Shared.REMOTES_FOLDER, START_TIMEOUT_S)
	if not remotes then
		info.error = "remotes missing"
		return {
			destroy = statue.destroy,
			info = info,
			shadows = false,
		}
	end
	const control = remotes:FindFirstChild(Shared.CONTROL) :: RemoteEvent
	const stream = remotes:FindFirstChild(Shared.STREAM) :: RemoteEvent
	const fast = remotes:FindFirstChild(Shared.FAST) :: UnreliableRemoteEvent

	const totals = newCounters()
	const liveTracker = newTracker()
	local windowTracker = newTracker()
	const connections: { RBXScriptConnection } = {}
	local started: { [string]: unknown }? = nil
	local stopped: { [string]: unknown }? = nil

	table.insert(
		connections,
		control.OnClientEvent:Connect(function(event: unknown, data: unknown)
			if typeof(data) ~= "table" then
				return
			end
			-- Type boundary: tables sent by server/Replication.luau.
			if event == "started" then
				started = data :: { [string]: unknown }
			elseif event == "stopped" then
				stopped = data :: { [string]: unknown }
			end
		end)
	)
	table.insert(
		connections,
		stream.OnClientEvent:Connect(function(kind: unknown, seq: unknown, payload: unknown)
			totals.reliableEvents += 1
			totals.reliableBytes += decodeReliable(kind, payload)
			if typeof(seq) == "number" then
				sink += seq
			end
		end)
	)
	table.insert(
		connections,
		fast.OnClientEvent:Connect(function(payload: unknown)
			if typeof(payload) ~= "buffer" or buffer.len(payload) < Shared.UNRELIABLE_HEADER then
				return
			end
			totals.unreliableEvents += 1
			totals.unreliableBytes += buffer.len(payload)
			const seq = buffer.readu32(payload, 0)
			sink += buffer.readf64(payload, 4) + decodeBuffer(payload)
			track(liveTracker, seq)
			track(windowTracker, seq)
		end)
	)
	for _, tag in Shared.TAGS do
		const function onTag()
			totals.tagChanges += 1
		end
		table.insert(connections, CollectionService:GetInstanceAddedSignal(tag):Connect(onTag))
		table.insert(connections, CollectionService:GetInstanceRemovedSignal(tag):Connect(onTag))
	end

	const function watch(inst: Instance)
		if inst:IsA("BasePart") then
			table.insert(
				connections,
				inst.Changed:Connect(function()
					totals.propertyChanges += 1
				end)
			)
		elseif inst:IsA("Configuration") then
			table.insert(
				connections,
				inst.AttributeChanged:Connect(function()
					totals.attributeChanges += 1
				end)
			)
		end
	end

	control:FireServer("start", variant, run.seed, run.durationS)
	const deadline = os.clock() + START_TIMEOUT_S
	while started == nil and os.clock() < deadline do
		task.wait()
	end
	const world =
		waitForChildAsync(Workspace, Shared.WORLD_FOLDER, math.max(1, deadline - os.clock()))
	if started and world then
		-- The pool may still be arriving; wait for all of it before listening, so warm-up starts
		-- with the full world.
		const pool = world:WaitForChild("Pool", START_TIMEOUT_S)
		while
			pool
			and #pool:GetChildren() < tier.parts
			and os.clock() < deadline + START_TIMEOUT_S
		do
			task.wait()
		end
		for _, d in world:GetDescendants() do
			watch(d)
		end
		table.insert(
			connections,
			world.DescendantAdded:Connect(function(d)
				totals.instancesAdded += 1
				watch(d)
			end)
		)
		table.insert(
			connections,
			world.DescendantRemoving:Connect(function()
				totals.instancesRemoved += 1
			end)
		)
		for k, v in started :: { [string]: unknown } do
			info[k] = v
		end
	else
		info.error = "server did not start the replication workload"
	end

	-- Live board, and network stats sampled over the measured window.
	local measuring = false
	local active = true
	local windowStart = 0
	local windowCounters = newCounters()
	const samples: { NetSample } = {}
	task.spawn(function()
		local last = table.clone(totals)
		local lastAt = os.clock()
		while active do
			task.wait(BOARD_INTERVAL_S)
			if not active then
				break
			end
			const now = os.clock()
			const d = diff(totals, last)
			const dt = now - lastAt
			last = table.clone(totals)
			lastAt = now
			const net = sampleNet()
			if measuring and net then
				table.insert(samples, net)
			end
			const loss = lossPct(liveTracker)
			const changes = (d.propertyChanges + d.instancesAdded + d.instancesRemoved) / dt
			statue.show(
				`{variant} tier · {if measuring then "measuring" else "warm-up"}`,
				-- The scene's own count leads: some clients (the web client, Studio) report 0 for
				-- Stats.DataReceiveKbps.
				`{round1(
					(d.reliableBytes + d.unreliableBytes) / dt / 1000
				)} KB/s remote payload · Stats {if net then round1(net.recv) else "?"} KB/s`,
				`remote {round1(d.reliableEvents / dt)}/s · unreliable {round1(
					d.unreliableEvents / dt
				)}/s · {round1(loss)}% lost`,
				`changes {math.floor(changes + 0.5)}/s · attributes {math.floor(
					d.attributeChanges / dt + 0.5
				)}/s · ping {if net then math.floor(net.ping + 0.5) else "?"} ms (context only)`
			)
		end
	end)

	const function mean(pick: (NetSample) -> number): number?
		if #samples == 0 then
			return nil
		end
		local total = 0
		for _, s in samples do
			total += pick(s)
		end
		return round1(total / #samples)
	end

	return {
		info = info,
		shadows = false,
		measure = {
			begin = function()
				windowTracker = newTracker()
				windowCounters = table.clone(totals)
				windowStart = os.clock()
				table.clear(samples)
				measuring = true
			end,
			finish = function(): { [string]: unknown }
				measuring = false
				const seconds = math.max(os.clock() - windowStart, 1e-6)
				const d = diff(totals, windowCounters)
				const loss, reorder = lossPct(windowTracker)
				const function rate(v: number): number
					return round1(v / seconds)
				end
				return {
					data_recv_kbps = mean(function(s)
						return s.recv
					end),
					data_send_kbps = mean(function(s)
						return s.send
					end),
					physics_recv_kbps = mean(function(s)
						return s.physRecv
					end),
					physics_send_kbps = mean(function(s)
						return s.physSend
					end),
					-- Context only: depends on the server region and the connection.
					network_ping_ms = mean(function(s)
						return s.ping
					end),
					reliable_events_per_s = rate(d.reliableEvents),
					-- Remote payload decoded per second in KB (1000 bytes): the scene's own count of
					-- reliable plus unreliable bytes, independent of the engine's Stats.
					payload_kbps = round1((d.reliableBytes + d.unreliableBytes) / seconds / 1000),
					reliable_bytes_per_s = rate(d.reliableBytes),
					unreliable_per_s = rate(d.unreliableEvents),
					unreliable_bytes_per_s = rate(d.unreliableBytes),
					unreliable_loss_pct = round1(loss),
					unreliable_out_of_order_pct = round1(reorder),
					instances_added_per_s = rate(d.instancesAdded),
					instances_removed_per_s = rate(d.instancesRemoved),
					property_changes_per_s = rate(d.propertyChanges),
					attribute_changes_per_s = rate(d.attributeChanges),
					tag_changes_per_s = rate(d.tagChanges),
				}
			end,
		},
		destroy = function()
			active = false
			-- Stop the traffic and wait for the server to confirm, so none reaches the next scene.
			control:FireServer("stop")
			const stopDeadline = os.clock() + STOP_TIMEOUT_S
			while started and stopped == nil and os.clock() < stopDeadline do
				task.wait()
			end
			if stopped then
				info.server = stopped
			elseif started then
				info.error = "server did not confirm stop"
			end
			for _, c in connections do
				c:Disconnect()
			end
			statue.destroy()
			sink = 0
		end,
	}
end

const Replication: Types.RenderScene = {
	variants = Shared.VARIANTS,
	buildAsync = buildAsync,
	scored = false,
}

return Replication
