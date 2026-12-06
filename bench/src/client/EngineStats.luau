--!strict
-- Stats values the engine exposes to game scripts. Some members are restricted on some clients
-- or versions, so each read is guarded and a missing value is simply left out.
const Stats = game:GetService("Stats")

const EngineStats = {}

const function try(out: { [string]: unknown }, key: string, read: () -> number)
	const ok, value = pcall(read)
	if ok and value == value then
		out[key] = math.floor(value * 100 + 0.5) / 100
	end
end

function EngineStats.sample(): { [string]: unknown }
	const out: { [string]: unknown } = {}
	try(out, "memory_mb", function()
		return Stats:GetTotalMemoryUsageMb()
	end)
	try(out, "instances", function()
		return Stats.InstanceCount
	end)
	try(out, "primitives", function()
		return Stats.PrimitivesCount
	end)
	try(out, "moving_primitives", function()
		return Stats.MovingPrimitivesCount
	end)
	try(out, "draw_calls", function()
		return Stats.SceneDrawcallCount
	end)
	try(out, "triangles", function()
		return Stats.SceneTriangleCount
	end)
	try(out, "shadow_draw_calls", function()
		return Stats.ShadowsDrawcallCount
	end)
	try(out, "ui_draw_calls", function()
		return Stats.UI2DDrawcallCount
	end)
	try(out, "render_cpu_ms", function()
		return Stats.RenderCPUFrameTime * 1000
	end)
	try(out, "render_gpu_ms", function()
		return Stats.RenderGPUFrameTime * 1000
	end)
	try(out, "heartbeat_ms", function()
		return Stats.HeartbeatTime * 1000
	end)
	try(out, "physics_step_ms", function()
		return Stats.PhysicsStepTime * 1000
	end)
	return out
end

return EngineStats
