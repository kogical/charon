--!strict
-- Example: read-only data, discriminated unions, Result<T, E>, and a boundary cast.

export type Result<T, E = string> =
	| { read ok: true, read value: T }
	| { read ok: false, read error: E }

export type ItemRarity = "Common" | "Rare" | "Epic"

export type ItemConfig = {
	read id: number,
	read displayName: string,
	read baseValue: number,
	read rarity: ItemRarity,
	read isHeavy: boolean,
}

export type EnemyState =
	| { read kind: "Idle" }
	| { read kind: "Patrolling", read waypointIndex: number }
	| { read kind: "Chasing", read targetUserId: number }

const ITEM_CATALOG: { [number]: ItemConfig } = {
	[1] = {
		id = 1,
		displayName = "Power Cell",
		baseValue = 250,
		rarity = "Epic",
		isHeavy = true,
	},
}

const function ok<T>(value: T): { read ok: true, read value: T }
	return { ok = true, value = value }
end

const function err<E>(message: E): { read ok: false, read error: E }
	return { ok = false, error = message }
end

const module = {}

function module.getItemConfig(itemId: number): Result<ItemConfig>
	const config = ITEM_CATALOG[itemId]
	if not config then
		return err(`Unknown item id: {itemId}`)
	end

	return ok(config)
end

function module.describeEnemyState(state: EnemyState): string
	if state.kind == "Idle" then
		return "Idle"
	elseif state.kind == "Patrolling" then
		return `Patrolling to waypoint {state.waypointIndex}`
	else
		return `Chasing player {state.targetUserId}`
	end
end

function module.readItemIdAttribute(instance: Instance): number?
	const rawValue: unknown = instance:GetAttribute("Item.Id")
	if typeof(rawValue) ~= "number" then
		return nil
	end

	-- Type boundary: the typeof check above proves rawValue is a number.
	return (rawValue :: any) :: number
end

return module
