---@meta

---@type unknown
source = nil

---@class EventHandler
---@field name string
---@field key integer

---@overload fun(name: string, method: fun(...): ...)
exports = {}

--- Trigger a coroutine when the event is called.
--- [Documentation](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/AddEventHandler/)<br>
--- Use this to listen for events, see the [events](https://docs.fivem.net/docs/scripting-manual/working-with-events/listening-for-events/) page for more info.
---@param eventName string the name of the event.
---@param eventRoutine function the coroutine to trigger.
---@return EventHandler
--- The events FiveM itself sends, with the arguments its documentation gives:
---@overload fun(eventName: 'onResourceStart', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onResourceStarting', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onResourceStop', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onClientResourceStart', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onClientResourceStop', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onServerResourceStart', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'onServerResourceStop', eventRoutine: fun(resourceName: string)): EventHandler
---@overload fun(eventName: 'gameEventTriggered', eventRoutine: fun(name: string, args: any[])): EventHandler
---@overload fun(eventName: 'populationPedCreating', eventRoutine: fun(x: number, y: number, z: number, model: integer, overrideCalls: table)): EventHandler
---@overload fun(eventName: 'mumbleConnected', eventRoutine: fun(address: string, isReconnecting: boolean)): EventHandler
---@overload fun(eventName: 'mumbleDisconnected', eventRoutine: fun(address: string)): EventHandler
---@overload fun(eventName: 'entityDamaged', eventRoutine: fun(victim: integer, culprit: integer, weapon: integer, baseDamage: number)): EventHandler
---@overload fun(eventName: 'playerConnecting', eventRoutine: fun(name: string, setKickReason: fun(reason: string), deferrals: table)): EventHandler
---@overload fun(eventName: 'playerDropped', eventRoutine: fun(reason: string, resourceName: string, clientDropReason: integer)): EventHandler
---@overload fun(eventName: 'entityCreated', eventRoutine: fun(entity: integer)): EventHandler
---@overload fun(eventName: 'entityCreating', eventRoutine: fun(entity: integer)): EventHandler
---@overload fun(eventName: 'entityRemoved', eventRoutine: fun(entity: integer)): EventHandler
---@overload fun(eventName: 'weaponDamageEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'explosionEvent', eventRoutine: fun(sender: integer, ev: table)): EventHandler
---@overload fun(eventName: 'startProjectileEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'ptFxEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'giveWeaponEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'removeWeaponEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'removeAllWeaponsEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'clearPedTasksEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'fireEvent', eventRoutine: fun(sender: integer, data: table)): EventHandler
---@overload fun(eventName: 'playerEnteredScope', eventRoutine: fun(data: table)): EventHandler
---@overload fun(eventName: 'playerLeftScope', eventRoutine: fun(data: table)): EventHandler
---@overload fun(eventName: 'rconCommand', eventRoutine: fun(commandName: string, args: string[])): EventHandler
function AddEventHandler(eventName, eventRoutine) end

---@param eventData EventHandler the return value of AddEventHandler.
function RemoveEventHandler(eventData) end

--- [Documentation](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/RegisterNetEvent/)<br>
--- Marks the event as safe for network use. This allows you to trigger the eventName event on the client from a server-side script.
--- If you do not provide a callback function, use [AddEventHandler](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/AddEventHandler/) to listen for the event after registering it.
---@param eventName string
---@param cb? fun(...) trigger a coroutine when the event is called.
---@return EventHandler? Returns nil if you don't specify a callback.
function RegisterNetEvent(eventName, cb) end

---@deprecated
RegisterServerEvent = RegisterNetEvent

--- [Documentation](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/TriggerEvent/)<br>
--- Allows you to trigger a specified event, optionally passing along additional data. This function is mainly used for communication between resources.
---@param eventName string
---@vararg ...
function TriggerEvent(eventName, ...) end

--- [Documentation](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/TriggerClientEvent/)<br>
--- Triggers an event on the specified client(s) and passes on any additional arguments.
---@param eventName string
---@param playerId integer
---@vararg ...
function TriggerClientEvent(eventName, playerId, ...) end

--- [Documentation](https://docs.fivem.net/docs/scripting-manual/working-with-events/triggering-events/)<br>
--- Latent events should be used when needing to transfer a large amount of data from **server -> client**, as latent events do not block the client's entire network channel, unlike `TriggerClientEvent`.
--- This is important for timeout functionality, as sending a large amount of data blocks the network for the client, and if blocked for too long, will result in the client timing out.
--- Latent events take an extra parameter `bps` which stands for 'bytes per second'; this defines how fast it should send data to the client.
---@param eventName string
---@param playerId integer
---@param bps number
---@vararg ...
function TriggerLatentClientEvent(eventName, playerId, bps, ...) end

--- [Documentation](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/TriggerServerEvent/)<br>
--- Allows you to trigger a server event from the client.
---@param eventName string
---@vararg ...
function TriggerServerEvent(eventName, ...) end

--- [Documentation](https://docs.fivem.net/docs/scripting-manual/working-with-events/triggering-events/)<br>
--- Latent events should be used when needing to transfer a large amount of data from **client -> server**, as latent events do not block the entire network channel, unlike `TriggerServerEvent`.
--- Latent events take an extra parameter `bps` which stands for 'bytes per second'; this defines how fast it should send data to the server.
---@param eventName string
---@param bps number
---@vararg ...
function TriggerLatentServerEvent(eventName, bps, ...) end
