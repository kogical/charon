--!strict
-- "replication": what server-to-client replication costs the client. It is not a ping or
-- network-latency test (those depend on the server region and the ISP).
--
-- `parts` and `events` measure bursts: the server parents a large model in one step, or fires
-- a volley of reliable events, a few times per run. For each burst the scene records the
-- frames from the request until it has fully arrived (plus a short settle), and reports the
-- worst frame and the stall: frame time above the client's own quiet baseline, summed. That
-- is the client deserializing, building instances and dispatching signals and handlers.
-- `stream` is a steady, busy game's traffic, reported as context (loss, payload rate, frame
-- times); the server caps each player's stream well below what costs a client measurable time.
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
const RunService = game:GetService("RunService")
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

const function median(values: { number }): number?
	if #values == 0 then
		return nil
	end
	const sorted = table.clone(values)
	table.sort(sorted)
	const mid = #sorted // 2
	return if #sorted % 2 == 1 then sorted[mid + 1] else (sorted[mid] + sorted[mid + 1]) / 2
end

const function round2(v: number?): number?
	return if v then math.floor(v * 100 + 0.5) / 100 else nil
end

-- One measured burst.
type BurstResult = {
	applyMs: number?,
	totalMs: number?,
	hitchMs: number,
	excessMs: number,
	baselineMs: number,
	timedOut: boolean,
	-- Share of the burst that had arrived when it finished or timed out (nil if none arrived
	-- or its size wasn't known yet): tells lost or late traffic apart from a slow client.
	arrivedPct: number?,
	-- Whether the server's "sent" acknowledgement for this burst arrived.
	acked: boolean,
}

const function decodeRecords(records: unknown)
	if typeof(records) ~= "table" then
		return
	end
	-- Type boundary: records written by server/Replication.luau sendBurst.
	for _, r in records :: { { id: number, name: string, pos: Vector3, alive: boolean } } do
		sink += r.id + #r.name + r.pos.Magnitude + (if r.alive then 1 else 0)
	end
end

const function buildBurstAsync(variant: string, run: Types.Run): Types.Built
	const burst = Shared.BURSTS[variant]
	const info: { [string]: unknown } = { variant = variant }
	const statue = Statue.build("Replication")
	statue.show(`{variant} burst`, "preparing the server…", "", nil)

	const remotes = waitForChildAsync(ReplicatedStorage, Shared.REMOTES_FOLDER, START_TIMEOUT_S)
	if not remotes then
		info.error = "remotes missing"
		return { destroy = statue.destroy, info = info, shadows = false }
	end
	const control = remotes:FindFirstChild(Shared.CONTROL) :: RemoteEvent
	const stream = remotes:FindFirstChild(Shared.STREAM) :: RemoteEvent

	const connections: { RBXScriptConnection } = {}
	local started: { [string]: unknown }? = nil
	local stopped: { [string]: unknown }? = nil
	-- The burst in flight: its number, when its first part arrived and when all of it had.
	local currentId = 0
	local received = 0
	local expected = math.huge
	local firstAt: number? = nil
	local doneAt: number? = nil
	-- Bursts the server acknowledged sending, and burst events for other bursts (late ones from
	-- a timed-out burst).
	const ackedIds: { [number]: true } = {}
	local strayEvents = 0
	-- When each burst was requested, and the latest a burst event arrived after its request.
	const requestedAt: { [number]: number } = {}
	local latestMs = 0
	-- Frame times (ms) while `recording`.
	const frames: { number } = {}
	local recording = false

	const function arrived(n: number)
		const now = os.clock()
		if firstAt == nil then
			firstAt = now
		end
		received += n
		if received >= expected and doneAt == nil then
			doneAt = now
		end
	end

	table.insert(
		connections,
		control.OnClientEvent:Connect(function(event: unknown, data: unknown)
			if typeof(data) ~= "table" then
				return
			end
			-- Type boundary: tables sent by server/Replication.luau.
			if event == "sent" then
				const id = (data :: { id: unknown }).id
				if typeof(id) == "number" then
					ackedIds[id] = true
				end
			elseif event == "started" then
				started = data :: { [string]: unknown }
			elseif event == "stopped" then
				stopped = data :: { [string]: unknown }
			end
		end)
	)
	-- Handlers like a game's: decode every event, read the attributes and tags of every part.
	table.insert(
		connections,
		stream.OnClientEvent:Connect(function(kind: unknown, id: unknown, payload: unknown)
			if kind ~= "burst" or typeof(payload) ~= "table" then
				return
			end
			const askedAt = if typeof(id) == "number" then requestedAt[id] else nil
			if askedAt then
				latestMs = math.max(latestMs, (os.clock() - askedAt) * 1000)
			end
			if id ~= currentId then
				strayEvents += 1
				return
			end
			-- Type boundary: shape written by server/Replication.luau sendBurst.
			const m = payload :: { i: number, n: number, records: unknown }
			decodeRecords(m.records)
			expected = m.n
			arrived(1)
		end)
	)
	table.insert(
		connections,
		RunService.PreRender:Connect(function(dt)
			if recording then
				table.insert(frames, dt * 1000)
			end
		end)
	)

	control:FireServer("start", variant, run.seed, run.durationS)
	const deadline = os.clock() + START_TIMEOUT_S
	while started == nil and os.clock() < deadline do
		task.wait()
	end
	const world =
		waitForChildAsync(Workspace, Shared.WORLD_FOLDER, math.max(1, deadline - os.clock()))
	if not (started and world) then
		info.error = "server did not start the replication workload"
	else
		for k, v in started :: { [string]: unknown } do
			info[k] = v
		end
		table.insert(
			connections,
			world.DescendantAdded:Connect(function(d)
				if d.Parent == world then
					if d:GetAttribute("burst") == currentId then
						const n = d:GetAttribute("parts")
						-- Its parts each fire DescendantAdded after it, and are counted there.
						expected = if typeof(n) == "number" then n else math.huge
					end
				elseif
					d:IsA("BasePart")
					and d.Parent
					and d.Parent:GetAttribute("burst") == currentId
				then
					const hp = d:GetAttribute("hp")
					if typeof(hp) == "number" then
						sink += hp
					end
					sink += #d:GetTags()
					arrived(1)
				end
			end)
		)
	end

	local active = true
	local measuring = false
	const results: { BurstResult } = {}
	-- The burst loop, cancelled when the scene ends so nothing from it reaches the next scene.
	local loop: thread? = nil

	-- Nil when the scene ended during the baseline.
	const function runBurst(): BurstResult?
		-- Quiet baseline first, so the stall is measured against this client's own frame time.
		table.clear(frames)
		recording = true
		task.wait(Shared.BASELINE_S)
		recording = false
		const baseline = median(frames) or 0
		-- The scene can end during the baseline. A request sent after that would reach the next
		-- scene's session on the server, which then counts one burst more than its client did.
		if not active then
			return nil
		end

		currentId += 1
		received = 0
		expected = math.huge
		firstAt = nil
		doneAt = nil
		table.clear(frames)
		recording = true
		const requestAt = os.clock()
		requestedAt[currentId] = requestAt
		-- The server labels the burst with this number, so the two sides can't drift apart.
		control:FireServer("burst", variant, currentId)
		while active and doneAt == nil and os.clock() - requestAt < Shared.BURST_TIMEOUT_S do
			task.wait()
		end
		task.wait(Shared.SETTLE_S)
		recording = false

		local hitch = 0
		local excess = 0
		for _, f in frames do
			hitch = math.max(hitch, f)
			excess += math.max(0, f - baseline)
		end
		const first = firstAt
		const done = doneAt
		const size = expected
		return {
			applyMs = if first and done then (done - first) * 1000 else nil,
			-- Includes the round trip to the server: context only.
			totalMs = if done then (done - requestAt) * 1000 else nil,
			hitchMs = hitch,
			excessMs = excess,
			baselineMs = baseline,
			timedOut = done == nil,
			arrivedPct = if size < math.huge and size > 0 then received / size * 100 else nil,
			acked = ackedIds[currentId] == true,
		}
	end

	if started and world then
		loop = task.spawn(function()
			while active do
				const counted = measuring
				const r = runBurst()
				if not active or not r then
					break
				end
				if counted and measuring then
					table.insert(results, r)
				end
				-- The large middle line fits about 16 characters; details go on the small lines.
				statue.show(
					`{variant} burst {currentId} · {if measuring then "measuring" else "warm-up"}`,
					if r.timedOut then "timed out" else `stall {round1(r.excessMs)} ms`,
					`worst frame {round1(r.hitchMs)} ms · arrived in {round1(r.applyMs or 0)} ms`,
					`baseline {round2(r.baselineMs)} ms · {#results} measured`
				)
				if burst.parts > 0 then
					-- Remove it before the next baseline, so removal doesn't land in it.
					control:FireServer("clear")
					const clearAt = os.clock()
					while
						active
						and #world:GetChildren() > 0
						and os.clock() - clearAt < STOP_TIMEOUT_S
					do
						task.wait()
					end
				end
			end
		end)
	end

	const function pick(field: (BurstResult) -> number?): { number }
		const out = {}
		for _, r in results do
			const v = field(r)
			if v then
				table.insert(out, v)
			end
		end
		return out
	end

	return {
		info = info,
		shadows = false,
		measure = {
			begin = function()
				table.clear(results)
				measuring = true
			end,
			finish = function(): { [string]: unknown }
				measuring = false
				local timedOut = 0
				local acked = 0
				for _, r in results do
					if r.timedOut then
						timedOut += 1
					end
					if r.acked then
						acked += 1
					end
				end
				-- Medians over the measured bursts. Stall and worst frame count only bursts that
				-- fully arrived: a timed-out burst trickles in for BURST_TIMEOUT_S, and its stall
				-- then measures the server's delivery more than the client.
				return {
					bursts = #results,
					timed_out = timedOut,
					server_acked = acked,
					stray_events = strayEvents,
					latest_event_ms = round2(latestMs),
					excess_ms = round2(median(pick(function(r)
						return if r.timedOut then nil else r.excessMs
					end))),
					hitch_ms = round2(median(pick(function(r)
						return if r.timedOut then nil else r.hitchMs
					end))),
					arrived_pct = round2(median(pick(function(r)
						return r.arrivedPct
					end))),
					apply_ms = round2(median(pick(function(r)
						return r.applyMs
					end))),
					total_ms = round2(median(pick(function(r)
						return r.totalMs
					end))),
					baseline_ms = round2(median(pick(function(r)
						return r.baselineMs
					end))),
				}
			end,
		},
		destroy = function()
			active = false
			if loop and coroutine.status(loop) ~= "dead" then
				task.cancel(loop)
			end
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

const function buildStreamAsync(variant: string, run: Types.Run): Types.Built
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

const function buildAsync(variant: string, run: Types.Run): Types.Built
	if Shared.BURSTS[variant] then
		return buildBurstAsync(variant, run)
	end
	return buildStreamAsync(variant, run)
end

const Replication: Types.RenderScene = {
	variants = Shared.VARIANTS,
	compare = Shared.COMPARE,
	buildAsync = buildAsync,
	scored = false,
}

return Replication
