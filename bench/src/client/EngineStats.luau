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
	try(out, "scene_draw_calls", function()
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
	-- The total, like the engine's own render stats (Ctrl+Shift+F2): shadow passes often
	-- outnumber the scene pass (one per shadow-casting light).
	local total = 0
	for _, key in { "scene_draw_calls", "shadow_draw_calls", "ui_draw_calls" } do
		const v = out[key]
		if typeof(v) == "number" then
			total += v
		end
	end
	out.draw_calls = total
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

const function num(stats: { [string]: unknown }, key: string): string
	const v = stats[key]
	if typeof(v) ~= "number" then
		return "–"
	end
	if v >= 1e6 then
		return string.format("%.2fM", v / 1e6)
	elseif v >= 1e4 then
		return string.format("%.1fk", v / 1e3)
	end
	return tostring(math.floor(v + 0.5))
end

-- The live overlay under the status line: what the engine reports drawing right now.
function EngineStats.hudText(fps: number): string
	const s = EngineStats.sample()
	return table.concat({
		`{math.floor(fps + 0.5)} FPS`,
		`draw calls {num(s, "draw_calls")}: scene {num(s, "scene_draw_calls")} · shadow {num(
			s,
			"shadow_draw_calls"
		)} · UI {num(s, "ui_draw_calls")}`,
		`triangles {num(s, "triangles")} · instances {num(s, "instances")} · {num(s, "memory_mb")} MB`,
		`physics {num(s, "physics_step_ms")} ms · moving parts {num(s, "moving_primitives")}`,
		"Ctrl+Shift+F2 for more stats",
	}, "\n")
end

return EngineStats
