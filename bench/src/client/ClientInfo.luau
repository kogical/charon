--!strict
--!nolint DeprecatedApi
-- Client details reported with every run. `version()` is deprecated but is the only client
-- version a game script can read (RunService:GetRobloxVersion and Lighting.Technology are
-- RobloxScriptSecurity), hence the nolint for this file only.
const GuiService = game:GetService("GuiService")
const UserInputService = game:GetService("UserInputService")
const Workspace = game:GetService("Workspace")

const ClientInfo = {}

const function qualityLevel(): string
	const ok, value = pcall(function(): string
		return UserSettings():GetService("UserGameSettings").SavedQualityLevel.Name
	end)
	return if ok then value else "unknown"
end

const function clientVersion(): string
	-- selene: allow(undefined_variable)
	const ok, value = pcall(version)
	return if ok then value else "unknown"
end

-- Wait (up to `timeout` s) until the camera has its real size; it is 1x1 at start-up.
function ClientInfo.waitForViewportAsync(timeout: number)
	const deadline = os.clock() + timeout
	while Workspace.CurrentCamera.ViewportSize.X <= 1 and os.clock() < deadline do
		task.wait()
	end
end

function ClientInfo.collect(): { [string]: unknown }
	const viewport = Workspace.CurrentCamera.ViewportSize
	return {
		client_version = clientVersion(),
		place_id = game.PlaceId,
		place_version = game.PlaceVersion,
		quality = qualityLevel(),
		resolution = { math.floor(viewport.X), math.floor(viewport.Y) },
		touch = UserInputService.TouchEnabled,
		keyboard = UserInputService.KeyboardEnabled,
		ten_foot = GuiService:IsTenFootInterface(),
	}
end

return ClientInfo
