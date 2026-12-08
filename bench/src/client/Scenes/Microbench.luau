--!strict
-- "luau": microbenchmarks reported as ops/s. Each benchmark runs in timed batches: one untimed
-- warm-up batch, then batches until MEASURE_S of measured time. Batches are sized to ~20 ms so
-- the client keeps rendering between them. No --!native: the default script mode is measured.
const Statue = require("./Statue")

export type Result =
	{ group: string, name: string, ops_per_s: number, ops: number, seconds: number }

type Bench = {
	group: string,
	name: string,
	-- Runs `n` operations and returns the seconds they took.
	run: (n: number) -> number,
	-- Batch size for frame-bound work, where calibrating on wall time makes no sense.
	fixedN: number?,
}

const GROUP_TITLES: { [string]: string } = {
	alloc = "Allocation & GC",
	sched = "Coroutines & task scheduler",
	bridge = "Engine bridge (Instance & math APIs)",
	compute = "Pure compute",
}
const MEASURE_S = 1
const BATCH_S = 0.02

-- Results feed this _sink so no loop is dead code.
local _sink: any = nil
local sinkNumber = 0

const function timed(body: (n: number) -> ()): (n: number) -> number
	return function(n: number): number
		const t0 = os.clock()
		body(n)
		return os.clock() - t0
	end
end

-- For work that completes at a later resumption point (deferred threads, deferred signals):
-- `start` queues n operations and returns a setter; the last operation calls `finish` and the
-- elapsed time runs from the start of queueing to that call.
const function untilDone(start: (n: number, finish: () -> ()) -> ()): (n: number) -> number
	return function(n: number): number
		local doneAt: number? = nil
		const t0 = os.clock()
		start(n, function()
			doneAt = os.clock()
		end)
		while doneAt == nil do
			task.wait()
		end
		return (doneAt :: number) - t0
	end
end

const Vec = {}
Vec.__index = Vec
type Vec = typeof(setmetatable({} :: { x: number, y: number }, Vec))
function Vec.new(x: number, y: number): Vec
	return setmetatable({ x = x, y = y }, Vec)
end
function Vec.add(self: Vec, o: Vec): Vec
	return Vec.new(self.x + o.x, self.y + o.y)
end
function Vec.dot(self: Vec, o: Vec): number
	return self.x * o.x + self.y * o.y
end

const function fib(n: number): number
	if n < 2 then
		return n
	end
	return fib(n - 1) + fib(n - 2)
end

const function benches(): { Bench }
	const rng = Random.new(1)
	const sortSource: { number } = {}
	for i = 1, 1000 do
		sortSource[i] = rng:NextNumber()
	end
	const holder = Instance.new("Folder")
	const probe = Instance.new("Part")
	probe.Anchored = true
	probe.Parent = holder
	const bindable = Instance.new("BindableEvent")

	return {
		-- Allocation and GC.
		{
			group = "alloc",
			name = "table_small",
			run = timed(function(n)
				for i = 1, n do
					_sink = { x = i, y = i, z = i }
				end
			end),
		},
		{
			group = "alloc",
			name = "table_array16",
			run = timed(function(n)
				for i = 1, n do
					_sink = table.create(16, i)
				end
			end),
		},
		{
			group = "alloc",
			name = "closure",
			run = timed(function(n)
				for i = 1, n do
					_sink = function()
						return i
					end
				end
			end),
		},
		{
			group = "alloc",
			name = "string_concat",
			run = timed(function(n)
				for i = 1, n do
					_sink = "item" .. i
				end
			end),
		},
		{
			group = "alloc",
			name = "string_format",
			run = timed(function(n)
				for i = 1, n do
					_sink = string.format("%d:%s:%.2f", i, "x", i * 0.5)
				end
			end),
		},
		{
			group = "alloc",
			name = "string_builder_100",
			run = timed(function(n)
				const parts = table.create(100)
				for i = 1, n do
					for j = 1, 100 do
						parts[j] = tostring(i + j)
					end
					_sink = table.concat(parts, ",")
				end
			end),
		},
		{
			group = "alloc",
			name = "buffer_rw_u32",
			run = timed(function(n)
				const b = buffer.create(4096)
				local acc = 0
				for i = 1, n do
					const off = (i % 1024) * 4
					buffer.writeu32(b, off, i)
					acc += buffer.readu32(b, off)
				end
				sinkNumber += acc
			end),
		},
		-- Coroutines and the task scheduler.
		{
			group = "sched",
			name = "coroutine_create_resume",
			run = timed(function(n)
				const f = function(x: number): number
					return x + 1
				end
				for i = 1, n do
					const co = coroutine.create(f)
					coroutine.resume(co, i)
				end
			end),
		},
		{
			group = "sched",
			name = "coroutine_yield_resume",
			run = timed(function(n)
				const co = coroutine.create(function()
					while true do
						coroutine.yield()
					end
				end)
				for _ = 1, n do
					coroutine.resume(co)
				end
			end),
		},
		{
			group = "sched",
			name = "coroutine_wrap",
			run = timed(function(n)
				for i = 1, n do
					_sink = coroutine.wrap(function(x: number)
						return x
					end)(i)
				end
			end),
		},
		{
			group = "sched",
			name = "task_spawn",
			run = timed(function(n)
				const f = function(x: number)
					sinkNumber += x
				end
				for i = 1, n do
					task.spawn(f, i)
				end
			end),
		},
		{
			group = "sched",
			name = "task_defer",
			run = untilDone(function(n, finish)
				local count = 0
				const f = function()
					count += 1
					if count == n then
						finish()
					end
				end
				for _ = 1, n do
					task.defer(f)
				end
			end),
		},
		{
			group = "sched",
			name = "task_delay0",
			fixedN = 2000,
			run = untilDone(function(n, finish)
				local count = 0
				const f = function()
					count += 1
					if count == n then
						finish()
					end
				end
				for _ = 1, n do
					task.delay(0, f)
				end
			end),
		},
		{
			-- Threads that each task.wait() once: resumptions are frame-bound, so this mostly
			-- measures how many waiting threads the scheduler wakes per second.
			group = "sched",
			name = "task_wait_churn",
			fixedN = 2000,
			run = untilDone(function(n, finish)
				local count = 0
				const f = function()
					task.wait()
					count += 1
					if count == n then
						finish()
					end
				end
				for _ = 1, n do
					task.spawn(f)
				end
			end),
		},
		-- Engine bridge.
		{
			group = "bridge",
			name = "property_get",
			run = timed(function(n)
				local acc = 0
				for _ = 1, n do
					acc += probe.Position.X
				end
				sinkNumber += acc
			end),
		},
		{
			group = "bridge",
			name = "property_set",
			run = timed(function(n)
				for i = 1, n do
					probe.Transparency = (i % 2) * 0.5
				end
			end),
		},
		{
			group = "bridge",
			name = "instance_new_destroy",
			run = timed(function(n)
				for _ = 1, n do
					const p = Instance.new("Part")
					p.Parent = holder
					p:Destroy()
				end
			end),
		},
		{
			-- BindableEvent on purpose: it is the engine signal path being measured.
			group = "bridge",
			name = "bindable_fire",
			run = untilDone(function(n, finish)
				local count = 0
				const conn = bindable.Event:Connect(function()
					count += 1
					if count == n then
						finish()
					end
				end)
				for i = 1, n do
					bindable:Fire(i)
				end
				task.defer(function()
					-- Disconnect once every deferred handler has run.
					while count < n do
						task.wait()
					end
					conn:Disconnect()
				end)
			end),
		},
		{
			group = "bridge",
			name = "cframe_math",
			run = timed(function(n)
				local cf = CFrame.new(1, 2, 3)
				const step = CFrame.Angles(0.01, 0.02, 0.03) + Vector3.new(0.1, 0, 0)
				for _ = 1, n do
					cf = (cf * step):Inverse():Inverse()
				end
				_sink = cf
			end),
		},
		{
			group = "bridge",
			name = "vector3_math",
			run = timed(function(n)
				local v = Vector3.new(1, 2, 3)
				const a = Vector3.new(0.5, -0.25, 0.125)
				local acc = 0
				for _ = 1, n do
					v = (v + a) * 0.999
					acc += v:Dot(a) + v:Cross(a).Magnitude
				end
				sinkNumber += acc
			end),
		},
		-- Pure compute.
		{
			group = "compute",
			name = "numeric_loop",
			run = timed(function(n)
				local acc = 0
				for i = 1, n do
					acc += math.sqrt(i) * math.sin(i)
				end
				sinkNumber += acc
			end),
		},
		{
			group = "compute",
			name = "metatable_oop",
			run = timed(function(n)
				local v = Vec.new(0, 0)
				const d = Vec.new(1, 2)
				local acc = 0
				for _ = 1, n do
					v = v:add(d)
					acc += v:dot(d)
				end
				sinkNumber += acc
			end),
		},
		{
			group = "compute",
			name = "function_calls_fib20",
			run = timed(function(n)
				for _ = 1, n do
					sinkNumber += fib(20)
				end
			end),
		},
		{
			group = "compute",
			name = "table_sort_1000",
			run = timed(function(n)
				for _ = 1, n do
					const t = table.clone(sortSource)
					table.sort(t)
					_sink = t
				end
			end),
		},
	}
end

-- Pick a batch size whose run takes about BATCH_S.
const function calibrate(bench: Bench): number
	local n = 1
	while n < 1e8 do
		const dt = bench.run(n)
		if dt >= BATCH_S / 4 then
			return math.max(1, math.floor(n * BATCH_S / dt))
		end
		n *= 4
	end
	return n
end

const function measureAsync(bench: Bench): Result
	const n = bench.fixedN or calibrate(bench)
	bench.run(n)
	local ops = 0
	local seconds = 0
	while seconds < MEASURE_S do
		task.wait()
		seconds += bench.run(n)
		ops += n
	end
	return {
		group = bench.group,
		name = bench.name,
		ops = ops,
		seconds = seconds,
		ops_per_s = ops / seconds,
	}
end

const Microbench = {}

-- Run every benchmark; `onResult` is called after each.
const function formatRate(opsPerS: number): string
	if opsPerS >= 1e6 then
		return string.format("%.1f M ops/s", opsPerS / 1e6)
	elseif opsPerS >= 1e3 then
		return string.format("%.1f k ops/s", opsPerS / 1e3)
	end
	return string.format("%.0f ops/s", opsPerS)
end

-- Run every benchmark in front of the Luau statue; `onResult` is called after each.
function Microbench.runAsync(onResult: (Result) -> ())
	const statue = Statue.build("Luau microbenchmarks")
	const list = benches()
	local last: string? = nil
	for i, bench in list do
		statue.show(GROUP_TITLES[bench.group] or bench.group, bench.name, `{i} of {#list}`, last)
		const result = measureAsync(bench)
		last = `last: {bench.name} {formatRate(result.ops_per_s)}`
		onResult(result)
	end
	statue.destroy()
	_sink = nil
end

return Microbench
