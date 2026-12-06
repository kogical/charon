--!strict
-- Small helpers for procedural scene building.
const Build = {}

export type PartProps = {
	size: Vector3,
	cframe: CFrame,
	color: Color3?,
	material: Enum.Material?,
	shape: Enum.PartType?,
	transparency: number?,
	parent: Instance,
}

-- An anchored, non-colliding part (scene geometry never needs collisions, except floors).
function Build.part(props: PartProps): Part
	const p = Instance.new("Part")
	p.Anchored = true
	p.CanCollide = false
	p.CanTouch = false
	p.CanQuery = false
	p.CastShadow = true
	p.TopSurface = Enum.SurfaceType.Smooth
	p.BottomSurface = Enum.SurfaceType.Smooth
	if props.shape then
		p.Shape = props.shape
	end
	p.Size = props.size
	p.CFrame = props.cframe
	p.Color = props.color or Color3.new(0.6, 0.6, 0.6)
	p.Material = props.material or Enum.Material.SmoothPlastic
	p.Transparency = props.transparency or 0
	p.Parent = props.parent
	return p
end

-- A floor the character can stand on in Roam.
function Build.floor(
	size: Vector3,
	cframe: CFrame,
	color: Color3,
	material: Enum.Material,
	parent: Instance
): Part
	const p = Build.part({
		size = size,
		cframe = cframe,
		color = color,
		material = material,
		parent = parent,
	})
	p.CanCollide = true
	p.CanQuery = true
	return p
end

-- Calls task.wait() every `every` ticks so long builds don't hit the script timeout and the
-- loading status keeps drawing.
function Build.pacer(every: number): () -> ()
	local n = 0
	return function()
		n += 1
		if n % every == 0 then
			task.wait()
		end
	end
end

-- A random color from a seeded generator.
function Build.color(rng: Random, lo: number?, hi: number?): Color3
	const a = lo or 0.2
	const b = hi or 0.9
	return Color3.new(rng:NextNumber(a, b), rng:NextNumber(a, b), rng:NextNumber(a, b))
end

return Build
