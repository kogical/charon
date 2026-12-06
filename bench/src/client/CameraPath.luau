--!strict
-- Time-based scripted camera: the camera position and look-at point follow Catmull-Rom splines
-- through key points, parameterised by elapsed wall time, so every client sees the same view at
-- the same second regardless of frame rate.
const RunService = game:GetService("RunService")
const Workspace = game:GetService("Workspace")

export type Key = { pos: Vector3, look: Vector3 }

const BIND_NAME = "StyxCamera"

const CameraPath = {}

const function catmull(p0: Vector3, p1: Vector3, p2: Vector3, p3: Vector3, t: number): Vector3
	const t2 = t * t
	const t3 = t2 * t
	return 0.5
		* (
			(2 * p1)
			+ (p2 - p0) * t
			+ (2 * p0 - 5 * p1 + 4 * p2 - p3) * t2
			+ (3 * p1 - p0 - 3 * p2 + p3) * t3
		)
end

-- Camera CFrame at `alpha` (0..1) along the path.
function CameraPath.evaluate(keys: { Key }, alpha: number): CFrame
	const n = #keys
	if n == 1 then
		return CFrame.lookAt(keys[1].pos, keys[1].look)
	end
	const x = math.clamp(alpha, 0, 1) * (n - 1)
	const i = math.min(math.floor(x) + 1, n - 1)
	const t = x - (i - 1)
	const k0 = keys[math.max(i - 1, 1)]
	const k1 = keys[i]
	const k2 = keys[i + 1]
	const k3 = keys[math.min(i + 2, n)]
	const pos = catmull(k0.pos, k1.pos, k2.pos, k3.pos, t)
	const look = catmull(k0.look, k1.look, k2.look, k3.look, t)
	return CFrame.lookAt(pos, look)
end

-- Drive the camera along `keys` over `duration` seconds from now. Returns a stop function.
function CameraPath.play(keys: { Key }, duration: number): () -> ()
	const camera = Workspace.CurrentCamera
	camera.CameraType = Enum.CameraType.Scriptable
	camera.FieldOfView = 70
	const start = os.clock()
	RunService:BindToRenderStep(BIND_NAME, Enum.RenderPriority.Camera.Value + 1, function()
		camera.CFrame = CameraPath.evaluate(keys, (os.clock() - start) / duration)
	end)
	return function()
		RunService:UnbindFromRenderStep(BIND_NAME)
	end
end

return CameraPath
