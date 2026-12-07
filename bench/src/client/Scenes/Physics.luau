--!strict
-- "physics": 1.5k / 2k unanchored parts (blocks, balls and cylinders) in a walled pit, thrown
-- around by a schedule of impulses.
--
-- The schedule is computed from the seed before the scene starts: every kick's time, target
-- part and impulse is stored in a buffer, so no random numbers are drawn while measuring and
-- every run applies the same impulses in the same order. Kicks are applied by elapsed time,
-- not by frame: each frame applies every kick due by then, so a slow client applies the same
-- kicks, just batched into fewer frames. (The simulation itself is not bit-identical across
-- clients; the input is.)
const Workspace = game:GetService("Workspace")

const Build = require("../Build")
const Types = require("./Types")

const TIERS: { [string]: number } = { ["1.5k"] = 1_500, ["2k"] = 2_000 }
const KICK_HZ = 10
-- Share of the parts kicked by each kick event.
const KICK_SHARE = 0.04
const WALL_HEIGHT = 40
-- Velocity changes (studs/s); the impulse is this times the part's mass.
const KICK_UP = { 25, 70 }
const KICK_SIDE = 35
const KICK_SPIN = 6
-- Bytes per kick in the schedule: f32 time, u32 part, 3 f32 velocity change, 3 f32 spin.
const KICK_BYTES = 32
const SHAPES = { Enum.PartType.Block, Enum.PartType.Ball, Enum.PartType.Cylinder }
const MATERIALS = { Enum.Material.SmoothPlastic, Enum.Material.Wood, Enum.Material.Metal }

const function wall(size: Vector3, at: Vector3, parent: Instance)
	const p = Build.floor(
		size,
		CFrame.new(at),
		Color3.fromRGB(70, 74, 84),
		Enum.Material.Concrete,
		parent
	)
	p.CastShadow = false
end

-- Kicks for `seconds` of scene time, sorted by time.
const function schedule(rng: Random, count: number, seconds: number): (buffer, number)
	const perEvent = math.max(1, math.floor(count * KICK_SHARE))
	const events = math.ceil(seconds * KICK_HZ)
	const total = events * perEvent
	const b = buffer.create(total * KICK_BYTES)
	for e = 0, events - 1 do
		const t = e / KICK_HZ
		for k = 0, perEvent - 1 do
			const off = (e * perEvent + k) * KICK_BYTES
			buffer.writef32(b, off, t)
			buffer.writeu32(b, off + 4, rng:NextInteger(1, count))
			buffer.writef32(b, off + 8, rng:NextNumber(-KICK_SIDE, KICK_SIDE))
			buffer.writef32(b, off + 12, rng:NextNumber(KICK_UP[1], KICK_UP[2]))
			buffer.writef32(b, off + 16, rng:NextNumber(-KICK_SIDE, KICK_SIDE))
			buffer.writef32(b, off + 20, rng:NextNumber(-KICK_SPIN, KICK_SPIN))
			buffer.writef32(b, off + 24, rng:NextNumber(-KICK_SPIN, KICK_SPIN))
			buffer.writef32(b, off + 28, rng:NextNumber(-KICK_SPIN, KICK_SPIN))
		end
	end
	return b, total
end

const function keys(half: number): { { pos: Vector3, look: Vector3 } }
	const r = half + 50
	const out = {}
	for i = 0, 6 do
		const a = i / 6 * math.pi * 2
		table.insert(out, {
			pos = Vector3.new(math.cos(a) * r, if i % 2 == 0 then 70 else 45, math.sin(a) * r),
			look = Vector3.new(0, 4, 0),
		})
	end
	return out
end

const function buildAsync(variant: string, run: Types.Run): Types.Built
	const count = TIERS[variant] or TIERS["1.5k"]
	const rng = Random.new(run.seed + 4)
	const pace = Build.pacer(500)
	const root = Instance.new("Folder")
	root.Name = "StyxPhysics"
	-- Pit sized so the parts make a layer a few parts deep.
	const half = math.ceil(math.sqrt(count) * 1.4)
	const side = 2 * half
	Build.floor(
		Vector3.new(side + 8, 2, side + 8),
		CFrame.new(0, -1, 0),
		Color3.fromRGB(120, 124, 132),
		Enum.Material.Concrete,
		root
	)
	wall(Vector3.new(side + 8, WALL_HEIGHT, 4), Vector3.new(0, WALL_HEIGHT / 2, half + 2), root)
	wall(Vector3.new(side + 8, WALL_HEIGHT, 4), Vector3.new(0, WALL_HEIGHT / 2, -half - 2), root)
	wall(Vector3.new(4, WALL_HEIGHT, side), Vector3.new(half + 2, WALL_HEIGHT / 2, 0), root)
	wall(Vector3.new(4, WALL_HEIGHT, side), Vector3.new(-half - 2, WALL_HEIGHT / 2, 0), root)

	-- Parts start on a loose grid in layers above the floor and fall in during warm-up.
	const parts: { BasePart } = {}
	const perRow = math.floor(side / 4)
	for i = 1, count do
		const layer = (i - 1) // (perRow * perRow)
		const cell = (i - 1) % (perRow * perRow)
		const s = rng:NextNumber(1.5, 3.5)
		const p = Instance.new("Part")
		p.Shape = SHAPES[rng:NextInteger(1, #SHAPES)]
		p.Size = Vector3.new(s, s, s)
		p.Material = MATERIALS[rng:NextInteger(1, #MATERIALS)]
		p.Color = Build.color(rng)
		p.TopSurface = Enum.SurfaceType.Smooth
		p.BottomSurface = Enum.SurfaceType.Smooth
		p.CanTouch = false
		p.CanQuery = false
		p.CFrame = CFrame.new(
			(cell % perRow) * 4 - half + 2,
			4 + layer * 4,
			(cell // perRow) * 4 - half + 2
		) * CFrame.Angles(rng:NextNumber(0, 6), rng:NextNumber(0, 6), 0)
		p.Parent = root
		parts[i] = p
		pace()
	end
	const caption = Build.part({
		size = Vector3.one,
		cframe = CFrame.new(0, WALL_HEIGHT + 4, 0),
		transparency = 1,
		parent = root,
	})
	Build.label(caption, `physics: {count} unanchored parts`, 0, 400)

	const kicks, total = schedule(rng, count, run.durationS)
	root.Parent = Workspace
	-- Masses only exist once the parts are in the Workspace; read them once, up front.
	const masses: { number } = table.create(count, 0)
	for i, p in parts do
		masses[i] = p.AssemblyMass
	end

	local applied = 0
	return {
		keys = keys(half),
		update = function(t: number)
			while applied < total do
				const off = applied * KICK_BYTES
				if buffer.readf32(kicks, off) > t then
					break
				end
				const i = buffer.readu32(kicks, off + 4)
				const p = parts[i]
				const m = masses[i]
				p:ApplyImpulse(
					Vector3.new(
						buffer.readf32(kicks, off + 8),
						buffer.readf32(kicks, off + 12),
						buffer.readf32(kicks, off + 16)
					) * m
				)
				p:ApplyAngularImpulse(
					Vector3.new(
						buffer.readf32(kicks, off + 20),
						buffer.readf32(kicks, off + 24),
						buffer.readf32(kicks, off + 28)
					) * m
				)
				applied += 1
			end
		end,
		destroy = function()
			root:Destroy()
		end,
		info = {
			parts = count,
			kick_hz = KICK_HZ,
			kicks_per_event = math.max(1, math.floor(count * KICK_SHARE)),
			kicks = total,
		},
		shadows = true,
		clockTime = 14,
	}
end

const scene: Types.RenderScene = {
	variants = { "1.5k", "2k" },
	compare = { "2k" },
	buildAsync = buildAsync,
}

return scene
