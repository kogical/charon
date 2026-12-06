--!strict
-- Frame timing from RenderStepped, timed with os.clock (RenderStepped's own delta is clamped
-- and smoothed on some clients). Also keeps a frames-per-second series from the first
-- RenderStepped this script saw, for the cold-start ramp.
const RunService = game:GetService("RunService")

export type FrameStats = {
	frames: number,
	seconds: number,
	fps_avg: number,
	low1_fps: number,
	p50_ms: number,
	p99_ms: number,
	max_ms: number,
}

const MAX_RAMP_SECONDS = 3600

const FrameRecorder = {}

local lastClock: number? = nil
local rampStart: number? = nil
const rampCounts: { number } = table.create(MAX_RAMP_SECONDS, 0) :: { number }
local rampSeconds = 0
local recording = false
local samples: { number } = {}

const function onRenderStepped()
	const now = os.clock()
	if rampStart == nil then
		rampStart = now
	end
	const second = math.floor(now - (rampStart :: number)) + 1
	if second <= MAX_RAMP_SECONDS then
		rampCounts[second] += 1
		rampSeconds = math.max(rampSeconds, second)
	end
	if recording and lastClock then
		table.insert(samples, (now - lastClock) * 1000)
	end
	lastClock = now
end

const function percentile(sorted: { number }, p: number): number
	const n = #sorted
	if n == 0 then
		return 0
	end
	return sorted[math.clamp(math.ceil(n * p), 1, n)]
end

function FrameRecorder.start()
	RunService.RenderStepped:Connect(onRenderStepped)
end

-- Begin a measured window; frame times are collected until `stop`.
function FrameRecorder.begin()
	samples = {}
	recording = true
end

function FrameRecorder.stop(): FrameStats
	recording = false
	const n = #samples
	local total = 0
	for _, ms in samples do
		total += ms
	end
	const sorted = table.clone(samples)
	table.sort(sorted)
	-- 1% low: the frame rate over the slowest 1% of frames (mean of their frame times).
	const worst = math.max(1, math.ceil(n * 0.01))
	local worstTotal = 0
	for i = n, math.max(1, n - worst + 1), -1 do
		worstTotal += sorted[i]
	end
	return {
		frames = n,
		seconds = total / 1000,
		fps_avg = if total > 0 then n / (total / 1000) else 0,
		low1_fps = if worstTotal > 0 then 1000 / (worstTotal / math.min(worst, n)) else 0,
		p50_ms = percentile(sorted, 0.5),
		p99_ms = percentile(sorted, 0.99),
		max_ms = if n > 0 then sorted[n] else 0,
	}
end

-- Frames rendered in each whole second since the first RenderStepped (the last, partial
-- second is left out).
function FrameRecorder.rampSeries(): { number }
	const out: { number } = {}
	for i = 1, rampSeconds - 1 do
		out[i] = rampCounts[i]
	end
	return out
end

-- Seconds since the first RenderStepped, or 0 before it.
function FrameRecorder.sinceFirstFrame(): number
	return if rampStart then os.clock() - rampStart else 0
end

return FrameRecorder
