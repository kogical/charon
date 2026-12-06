--!strict
-- The local character is anchored and hidden while scenes run, and freed for Roam.
const Players = game:GetService("Players")
const Workspace = game:GetService("Workspace")

const Character = {}

const function setHidden(character: Model, hidden: boolean)
	for _, d in character:GetDescendants() do
		if d:IsA("BasePart") or d:IsA("Decal") then
			d.LocalTransparencyModifier = if hidden then 1 else 0
		end
	end
end

const function rootOf(character: Model): BasePart?
	return character:FindFirstChild("HumanoidRootPart") :: BasePart?
end

-- Anchor and hide the character (if it has spawned) and take over the camera.
function Character.park()
	const character = Players.LocalPlayer.Character
	if character then
		const root = rootOf(character)
		if root then
			root.Anchored = true
		end
		setHidden(character, true)
	end
end

-- Unanchor and show the character at `at` and give the camera back to it.
function Character.free(at: CFrame?)
	const character = Players.LocalPlayer.Character
	const camera = Workspace.CurrentCamera
	camera.CameraType = Enum.CameraType.Custom
	if not character then
		return
	end
	const root = rootOf(character)
	if root then
		if at then
			character:PivotTo(at)
		end
		root.Anchored = false
	end
	setHidden(character, false)
	const humanoid = character:FindFirstChildOfClass("Humanoid")
	if humanoid then
		camera.CameraSubject = humanoid
	end
end

return Character
