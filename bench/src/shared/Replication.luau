--!strict
-- The `replication` scene's contract between server and client: the steady-stream tier, the
-- burst sizes, names and the control protocol.
--
-- The scene measures what heavy server-to-client replication costs the client (frame time,
-- packet deserialization, DataModel changes, signal dispatch), not network latency. The
-- server only produces traffic while the client has asked for it (Control "start" … "stop"),
-- so the other scenes run with no extra traffic.

-- One tier of server traffic. Everything per tick happens TICK_HZ times a second.
export type Tier = {
	-- Server-owned anchored parts whose properties change every tick.
	read parts: number,
	read cframesPerTick: number,
	read colorsPerTick: number,
	read sizesPerTick: number,
	read transparenciesPerTick: number,
	-- Parts created per tick; each is destroyed CHURN_LIFETIME_TICKS later.
	read spawnsPerTick: number,
	-- Configuration instances carrying attributes, and attribute writes per tick.
	read attributeHolders: number,
	read attributesPerTick: number,
	-- CollectionService tags added per tick (the oldest tags are removed at the same rate).
	read tagsPerTick: number,
	-- Reliable RemoteEvent: small messages per tick, and a burst every BURST_EVERY_TICKS.
	read reliablePerTick: number,
	read burstSize: number,
	-- UnreliableRemoteEvent: packed buffers at this rate (at most two per server frame).
	read unreliableHz: number,
	read unreliableBytes: number,
	-- Unanchored server-owned parts kept moving by impulses (physics replication).
	read physicsParts: number,
	read impulsesPerTick: number,
}

const TIERS: { [string]: Tier } = {
	-- Roughly a busy game: about 40–50 KB/s received in total. Context for the bursts: a client
	-- that can't keep up with this shows loss or uneven frame times.
	stream = {
		parts = 200,
		cframesPerTick = 40,
		colorsPerTick = 8,
		sizesPerTick = 4,
		transparenciesPerTick = 8,
		spawnsPerTick = 2,
		attributeHolders = 40,
		attributesPerTick = 16,
		tagsPerTick = 4,
		reliablePerTick = 1,
		burstSize = 4,
		unreliableHz = 30,
		unreliableBytes = 512,
		physicsParts = 12,
		impulsesPerTick = 1,
	},
}

-- Burst variants: a lot arriving at once, like a map chunk loading or a round starting. A
-- steady stream costs every client too little to measure (the server keeps each player's
-- stream to about 50 KB/s), so these measure the hitch a burst causes instead.
export type Burst = {
	-- `parts`: parts in the model the server parents in one step; every `attributeEvery`-th
	-- part carries three attributes and every `tagEvery`-th a tag.
	read parts: number,
	read attributeEvery: number,
	read tagEvery: number,
	-- `events`: reliable events fired in one server frame, each with `records` table records.
	read events: number,
	read records: number,
}

const BURSTS: { [string]: Burst } = {
	-- Provisional sizes: calibrated on a live server before the suite version is final.
	parts = { parts = 3000, attributeEvery = 4, tagEvery = 8, events = 0, records = 0 },
	-- Reliable events queue behind the per-player bandwidth: 500 × 4 records arrived in about
	-- 0.13 s, so this (about 3× the bytes) should arrive in about half a second. Many events
	-- load per-event dispatch, many records the decoding (tables, strings, Vector3s, GC); at
	-- 500 × 4 a fast client's stall (~1 ms) sat inside the stall's own noise floor (positive
	-- frame-time jitter summed over the arrival window). Arrival over ~0.8 s means the server
	-- is throttling: then fewer, heavier events (500 × 12) instead of more bytes.
	events = { parts = 0, attributeEvery = 0, tagEvery = 0, events = 1000, records = 8 },
}

const Replication = {
	-- Property, attribute, tag and reliable-event rate: Roblox replicates property changes at
	-- about this rate, so faster writes would only be coalesced.
	TICK_HZ = 20,
	BURST_EVERY_TICKS = 20,
	CHURN_LIFETIME_TICKS = 20,
	-- Bytes at the start of every unreliable buffer: u32 sequence number, f64 server clock.
	UNRELIABLE_HEADER = 12,
	-- ReplicatedStorage folder holding the remotes, and the Workspace folder the server builds.
	REMOTES_FOLDER = "StyxReplication",
	WORLD_FOLDER = "StyxReplicationWorld",
	CONTROL = "Control",
	STREAM = "Stream",
	FAST = "Fast",
	-- Tags the server cycles through on pool parts.
	TAGS = { "StyxRepA", "StyxRepB", "StyxRepC", "StyxRepD" },
	-- Far behind the lobby camera, so the moving parts are never on screen: the scene measures
	-- receiving and applying changes, not drawing them.
	ORIGIN = Vector3.new(0, 200, 9000),
	-- The server stops on its own this long after the client's requested duration.
	SAFETY_MARGIN_S = 30,
	MAX_DURATION_S = 900,
	VARIANTS = { "stream", "parts", "events" },
	-- `stream` sits at the frame-rate cap on every client, so comparisons run only the bursts.
	COMPARE = { "parts", "events" },
	TIERS = TIERS,
	BURSTS = BURSTS,
	-- Each burst cycle: frames sampled while quiet (the baseline), the burst, then frames until
	-- it has fully arrived plus SETTLE_S; a burst that hasn't arrived after BURST_TIMEOUT_S is
	-- counted as timed out.
	BASELINE_S = 1,
	SETTLE_S = 0.5,
	BURST_TIMEOUT_S = 10,
}

return Replication
