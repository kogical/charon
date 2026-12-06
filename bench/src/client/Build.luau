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

-- A short floating caption above `adornee` saying what it is, so viewers can see what each
-- scene exercises. Captions are part of every client's scene, so they cost the same everywhere;
-- `maxDistance` keeps distant ones from drawing.
function Build.label(adornee: BasePart, text: string, height: number, maxDistance: number?)
	const gui = Instance.new("BillboardGui")
	gui.Name = "StyxLabel"
	gui.Size = UDim2.fromOffset(220, 26)
	gui.StudsOffsetWorldSpace = Vector3.new(0, height, 0)
	gui.MaxDistance = maxDistance or 90
	gui.LightInfluence = 0
	gui.ResetOnSpawn = false
	const l = Instance.new("TextLabel")
	l.BackgroundTransparency = 1
	l.Size = UDim2.fromScale(1, 1)
	l.FontFace = Font.fromEnum(Enum.Font.BuilderSansBold)
	l.TextSize = 18
	l.TextColor3 = Color3.new(1, 1, 1)
	l.Text = text
	const stroke = Instance.new("UIStroke")
	stroke.Color = Color3.fromRGB(16, 18, 24)
	stroke.Thickness = 1.5
	stroke.Transparency = 0.4
	stroke.Parent = l
	l.Parent = gui
	gui.Adornee = adornee
	gui.Parent = adornee
end

-- A random color from a seeded generator.
function Build.color(rng: Random, lo: number?, hi: number?): Color3
	const a = lo or 0.2
	const b = hi or 0.9
	return Color3.new(rng:NextNumber(a, b), rng:NextNumber(a, b), rng:NextNumber(a, b))
end

return Build
