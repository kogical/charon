--!strict
-- The `replication` scene's contract between server and client: tiers, names and the control
-- protocol.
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
	-- Roughly a busy game: about 40–50 KB/s received in total.
	light = {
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
	-- The highest rate that replicates cleanly (no throttling, unreliable drops or queue
	-- growth). Provisional: calibrated on a live server before the suite version is final.
	heavy = {
		parts = 600,
		cframesPerTick = 150,
		colorsPerTick = 30,
		sizesPerTick = 15,
		transparenciesPerTick = 30,
		spawnsPerTick = 6,
		attributeHolders = 120,
		attributesPerTick = 60,
		tagsPerTick = 12,
		reliablePerTick = 3,
		burstSize = 8,
		unreliableHz = 60,
		unreliableBytes = 800,
		physicsParts = 36,
		impulsesPerTick = 3,
	},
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
	VARIANTS = { "light", "heavy" },
	TIERS = TIERS,
}

return Replication
