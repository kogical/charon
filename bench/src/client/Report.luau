--!strict
-- `STYX {json}` output. Every event is one printed line so a host can scrape it from the
-- client's log (charon copies these lines into its --timeline). JSONEncode works with
-- HttpService.HttpEnabled off.
const HttpService = game:GetService("HttpService")

const Report = {}

-- Shared fields added to every event (run id, client label), set once the launch is known.
local context: { [string]: unknown } = {}

function Report.setContext(fields: { [string]: unknown })
	context = table.clone(fields)
end

function Report.emit(event: string, fields: { [string]: unknown }?)
	const out: { [string]: unknown } = table.clone(context)
	out.event = event
	out.t = math.floor(os.clock() * 1000 + 0.5) / 1000
	if fields then
		for k, v in fields do
			out[k] = v
		end
	end
	print("STYX " .. HttpService:JSONEncode(out))
end

-- Round for output; JSON has no NaN or infinity, so those become nil.
function Report.round(value: number, digits: number?): number?
	if value ~= value or value == math.huge or value == -math.huge then
		return nil
	end
	const scale = 10 ^ (digits or 2)
	return math.floor(value * scale + 0.5) / scale
end

return Report
