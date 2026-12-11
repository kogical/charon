--!strict
-- Example: a server module with a per-player cleanup scope (Trove), a typed
-- point-in-time signal (LemonSignal), and path lookups (Tree).
-- Package paths assume Wally packages synced to ReplicatedStorage/Packages.

const Players = game:GetService("Players")

const LemonSignal = require("@game/ReplicatedStorage/Packages/LemonSignal")
const Tree = require("@game/ReplicatedStorage/Packages/Tree")
const Trove = require("@game/ReplicatedStorage/Packages/Trove")

type Trove = typeof(Trove.new())

export type Session = {
	read user: User,
	coins: number,
}

const MAX_DEPOSIT = 1_000_000

local stopObservingPlayers: (() -> ())? = nil
const sessions: { [Player]: Session } = {}

-- Runs the callback for every current and future player. Each player gets a
-- Trove that is cleaned up when they leave, so callers never pair
-- PlayerAdded/PlayerRemoving by hand.
const function observePlayers(callback: (player: Player, playerTrove: Trove) -> ()): () -> ()
	const troves: { [Player]: Trove } = {}

	const function onPlayerAdded(player: Player)
		if troves[player] then
			return
		end
		const playerTrove = Trove.new()
		troves[player] = playerTrove
		task.spawn(callback, player, playerTrove)
	end

	const addedConnection = Players.PlayerAdded:Connect(onPlayerAdded)
	const removingConnection = Players.PlayerRemoving:Connect(function(player)
		const playerTrove = troves[player]
		if playerTrove then
			troves[player] = nil
			playerTrove:Destroy()
		end
	end)

	for _, player in Players:GetPlayers() do
		onPlayerAdded(player)
	end

	return function()
		addedConnection:Disconnect()
		removingConnection:Disconnect()
		for _, playerTrove in troves do
			playerTrove:Destroy()
		end
		table.clear(troves)
	end
end

const module = {}

-- Point-in-time event: subscribers only care about future deposits.
module.coinsDeposited = LemonSignal.new() :: LemonSignal.Signal<Player, number>

function module.init()
	stopObservingPlayers = observePlayers(function(player, playerTrove)
		sessions[player] = { user = player.User, coins = 0 }

		playerTrove:Add(function()
			sessions[player] = nil
		end)
	end)
end

function module.depositCoins(player: Player, amount: number): boolean
	-- Reject NaN, infinity, amounts below one coin, and anything over the cap.
	if amount ~= amount or amount < 1 or amount > MAX_DEPOSIT then
		return false
	end

	const session = sessions[player]
	if not session then
		return false
	end

	const deposited = math.floor(amount)
	session.coins += deposited
	module.coinsDeposited:Fire(player, deposited)
	return true
end

function module.findSpawnPad(arena: Model): BasePart
	-- The pad is part of the saved prefab, so it always exists: no WaitForChild, no nil check.
	return Tree.Find(arena, "SpawnZone/Pad", "BasePart") :: BasePart
end

function module.destroy()
	if stopObservingPlayers then
		stopObservingPlayers()
		stopObservingPlayers = nil
	end
	module.coinsDeposited:Destroy()
end

return module
