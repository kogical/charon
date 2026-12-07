--!strict
-- `STYX {json}` output. Every event is one printed line so a host can scrape it from the
-- client's log (charon copies these lines into its --timeline). JSONEncode works with
-- HttpService.HttpEnabled off.
const HttpService = game:GetService("HttpService")

const Report = {}

-- Shared fields added to every event (run id, client label), set once the launch is known.
local context: { [string]: unknown } = {}
-- Longest STYX line printed whole, and the raw JSON per `part` event above that.
const MAX_LINE = 700
const PART_CHUNK = 400
local partId = 0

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
	const json = HttpService:JSONEncode(out)
	if #json <= MAX_LINE then
		print("STYX " .. json)
		return
	end
	-- Clients cut long log lines (the web client at ~970 characters), so a long event goes out as
	-- numbered `part` events, each a valid STYX line; readers join the chunks in order and decode
	-- the result. Chunks are escaped inside a JSON string, so they are kept well under the limit.
	partId += 1
	const chunks: { string } = {}
	local pos = 1
	while pos <= #json do
		local stop = math.min(pos + PART_CHUNK - 1, #json)
		-- End on a character boundary: never split a UTF-8 sequence (continuation bytes 0x80–0xBF).
		while stop < #json and stop > pos do
			const b = string.byte(json, stop + 1)
			if b < 0x80 or b >= 0xC0 then
				break
			end
			stop -= 1
		end
		table.insert(chunks, string.sub(json, pos, stop))
		pos = stop + 1
	end
	for i, chunk in chunks do
		print("STYX " .. HttpService:JSONEncode({
			event = "part",
			id = partId,
			i = i,
			n = #chunks,
			chunk = chunk,
		}))
	end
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
