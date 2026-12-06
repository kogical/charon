--!strict
-- Menu, status line, live stats overlay and results panel. Kept small so the UI itself costs
-- next to nothing while scenes are measured (the overlay is one label redrawn twice a second).
const GuiService = game:GetService("GuiService")
const Players = game:GetService("Players")

export type ResultRow = { read label: string, read value: string }

const TOKENS = {
	ink = Color3.fromRGB(16, 18, 24),
	panel = Color3.fromRGB(24, 27, 36),
	text = Color3.fromRGB(236, 238, 244),
	muted = Color3.fromRGB(150, 156, 172),
	accent = Color3.fromRGB(92, 160, 255),
	font = Font.fromEnum(Enum.Font.BuilderSans),
	fontBold = Font.fromEnum(Enum.Font.BuilderSansBold),
	fontMono = Font.fromEnum(Enum.Font.RobotoMono),
	sizeTitle = 28,
	sizeBody = 18,
	sizeSmall = 14,
	radius = UDim.new(0, 10),
	panelTransparency = 0.1,
}

const Ui = {}

local root: ScreenGui? = nil
local statusLabel: TextLabel? = nil
local hudLabel: TextLabel? = nil

const function panelTransparency(): number
	-- PreferredTransparency 0 asks for opaque panels.
	return TOKENS.panelTransparency * GuiService.PreferredTransparency
end

const function label(parent: Instance, text: string, size: number, bold: boolean?): TextLabel
	const l = Instance.new("TextLabel")
	l.BackgroundTransparency = 1
	l.AutomaticSize = Enum.AutomaticSize.XY
	l.Size = UDim2.new()
	l.FontFace = if bold then TOKENS.fontBold else TOKENS.font
	l.TextSize = size
	l.TextColor3 = TOKENS.text
	l.TextXAlignment = Enum.TextXAlignment.Left
	l.Text = text
	l.Parent = parent
	return l
end

const function panel(name: string): Frame
	const f = Instance.new("Frame")
	f.Name = name
	f.AnchorPoint = Vector2.new(0.5, 0.5)
	f.Position = UDim2.fromScale(0.5, 0.5)
	f.AutomaticSize = Enum.AutomaticSize.XY
	f.Size = UDim2.new()
	f.BackgroundColor3 = TOKENS.panel
	f.BackgroundTransparency = panelTransparency()
	const corner = Instance.new("UICorner")
	corner.CornerRadius = TOKENS.radius
	corner.Parent = f
	const pad = Instance.new("UIPadding")
	pad.PaddingTop = UDim.new(0, 20)
	pad.PaddingBottom = UDim.new(0, 20)
	pad.PaddingLeft = UDim.new(0, 24)
	pad.PaddingRight = UDim.new(0, 24)
	pad.Parent = f
	const list = Instance.new("UIListLayout")
	list.Padding = UDim.new(0, 10)
	list.SortOrder = Enum.SortOrder.LayoutOrder
	list.Parent = f
	f.Parent = root
	return f
end

const function button(parent: Instance, text: string, onClick: () -> ()): TextButton
	const b = Instance.new("TextButton")
	b.AutoButtonColor = false
	b.AutomaticSize = Enum.AutomaticSize.X
	b.Size = UDim2.fromOffset(160, 40)
	b.BackgroundColor3 = TOKENS.accent
	b.FontFace = TOKENS.fontBold
	b.TextSize = TOKENS.sizeBody
	b.TextColor3 = TOKENS.ink
	b.Text = text
	const corner = Instance.new("UICorner")
	corner.CornerRadius = UDim.new(0, 8)
	corner.Parent = b
	const pad = Instance.new("UIPadding")
	pad.PaddingLeft = UDim.new(0, 16)
	pad.PaddingRight = UDim.new(0, 16)
	pad.Parent = b
	const scale = Instance.new("UIScale")
	scale.Parent = b
	b.MouseButton1Down:Connect(function()
		scale.Scale = 0.97
	end)
	b.MouseButton1Up:Connect(function()
		scale.Scale = 1
	end)
	b.MouseLeave:Connect(function()
		scale.Scale = 1
	end)
	b.Activated:Connect(function()
		onClick()
	end)
	b.Parent = parent
	return b
end

const function row(parent: Instance): Frame
	const f = Instance.new("Frame")
	f.BackgroundTransparency = 1
	f.AutomaticSize = Enum.AutomaticSize.XY
	f.Size = UDim2.new()
	const list = Instance.new("UIListLayout")
	list.FillDirection = Enum.FillDirection.Horizontal
	list.Padding = UDim.new(0, 12)
	list.SortOrder = Enum.SortOrder.LayoutOrder
	list.Parent = f
	f.Parent = parent
	return f
end

function Ui.mount()
	const gui = Instance.new("ScreenGui")
	gui.Name = "Styx"
	gui.ResetOnSpawn = false
	gui.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	gui.ScreenInsets = Enum.ScreenInsets.CoreUISafeInsets
	gui.DisplayOrder = 10
	root = gui
	const status = label(gui, "", TOKENS.sizeBody, true)
	status.Name = "Status"
	status.Position = UDim2.fromOffset(16, 12)
	const stroke = Instance.new("UIStroke")
	stroke.Color = TOKENS.ink
	stroke.Thickness = 1.5
	stroke.Transparency = 0.5
	stroke.Parent = status
	statusLabel = status
	const hud = label(gui, "", TOKENS.sizeSmall)
	hud.Name = "Hud"
	hud.Position = UDim2.fromOffset(16, 40)
	hud.FontFace = TOKENS.fontMono
	hud.TextColor3 = TOKENS.text
	const hudStroke = stroke:Clone()
	hudStroke.Parent = hud
	hudLabel = hud
	gui.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
end

function Ui.setStatus(text: string)
	if statusLabel then
		statusLabel.Text = text
	end
end

-- Live stats overlay under the status line ("" hides it).
function Ui.setHud(text: string)
	if hudLabel then
		hudLabel.Text = text
	end
end

export type MenuHandle = { setCountdown: (seconds: number?) -> (), close: () -> () }

-- Run parameters as typed in the menu; the caller validates them.
export type MenuFields = { seed: string, warmup: string, measure: string }

export type MenuOptions = {
	initial: MenuFields,
	onStart: (fields: MenuFields) -> (),
	onRoam: () -> (),
	-- Called when a field gains focus (the caller stops the auto-start countdown).
	onEdit: () -> (),
}

const function field(parent: Instance, order: number, caption: string, value: string): TextBox
	const line = row(parent)
	line.LayoutOrder = order
	const name = label(line, caption, TOKENS.sizeBody)
	name.TextColor3 = TOKENS.muted
	name.AutomaticSize = Enum.AutomaticSize.Y
	name.Size = UDim2.fromOffset(150, 0)
	const box = Instance.new("TextBox")
	box.Size = UDim2.fromOffset(180, 32)
	box.BackgroundColor3 = TOKENS.ink
	box.BackgroundTransparency = 0.2
	box.FontFace = TOKENS.fontMono
	box.TextSize = TOKENS.sizeBody
	box.TextColor3 = TOKENS.text
	box.TextXAlignment = Enum.TextXAlignment.Left
	box.ClearTextOnFocus = false
	box.Text = value
	const corner = Instance.new("UICorner")
	corner.CornerRadius = UDim.new(0, 6)
	corner.Parent = box
	const pad = Instance.new("UIPadding")
	pad.PaddingLeft = UDim.new(0, 10)
	pad.Parent = box
	box.Parent = line
	return box
end

-- Start/Roam menu with the run parameters. Countdown text shows under the buttons while set.
function Ui.showMenu(options: MenuOptions): MenuHandle
	const f = panel("Menu")
	label(f, "Styx", TOKENS.sizeTitle, true).LayoutOrder = 1
	const hint =
		label(f, "Benchmark: flyover scenes, physics and Luau microbenchmarks.", TOKENS.sizeSmall)
	hint.TextColor3 = TOKENS.muted
	hint.LayoutOrder = 2
	const seed = field(f, 3, "Seed", options.initial.seed)
	const warmup = field(f, 4, "Warm-up (s)", options.initial.warmup)
	const measure = field(f, 5, "Measure (s)", options.initial.measure)
	for _, box in { seed, warmup, measure } do
		box.Focused:Connect(function()
			options.onEdit()
		end)
	end
	const note =
		label(f, "Other values than the defaults mark results as non-standard.", TOKENS.sizeSmall)
	note.TextColor3 = TOKENS.muted
	note.LayoutOrder = 6
	const buttons = row(f)
	buttons.LayoutOrder = 7
	button(buttons, "Start", function()
		options.onStart({ seed = seed.Text, warmup = warmup.Text, measure = measure.Text })
	end)
	button(buttons, "Roam", options.onRoam)
	const countdownLabel = label(f, "", TOKENS.sizeSmall)
	countdownLabel.TextColor3 = TOKENS.muted
	countdownLabel.LayoutOrder = 8
	countdownLabel.Visible = false
	return {
		setCountdown = function(seconds: number?)
			countdownLabel.Visible = seconds ~= nil
			if seconds then
				countdownLabel.Text =
					`Starting automatically in {seconds} s. Editing a field or Roam cancels.`
			end
		end,
		close = function()
			f:Destroy()
		end,
	}
end

-- Final results; `onBack` returns to the menu.
function Ui.showResults(title: string, rows: { ResultRow }, onBack: () -> ()): () -> ()
	const f = panel("Results")
	label(f, title, TOKENS.sizeTitle, true).LayoutOrder = 0
	for i, r in rows do
		const line = row(f)
		line.LayoutOrder = i
		const name = label(line, r.label, TOKENS.sizeBody)
		name.TextColor3 = TOKENS.muted
		name.AutomaticSize = Enum.AutomaticSize.Y
		name.Size = UDim2.fromOffset(260, 0)
		label(line, r.value, TOKENS.sizeBody, true)
	end
	const back = row(f)
	back.LayoutOrder = #rows + 1
	button(back, "Menu", onBack)
	return function()
		f:Destroy()
	end
end

-- Small corner button shown while roaming.
function Ui.showRoamBar(onMenu: () -> ()): () -> ()
	const holder = Instance.new("Frame")
	holder.BackgroundTransparency = 1
	holder.AnchorPoint = Vector2.new(1, 0)
	holder.Position = UDim2.new(1, -16, 0, 12)
	holder.AutomaticSize = Enum.AutomaticSize.XY
	holder.Size = UDim2.new()
	holder.Parent = root
	button(holder, "Menu", onMenu)
	return function()
		holder:Destroy()
	end
end

return Ui
