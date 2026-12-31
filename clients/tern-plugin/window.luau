--!nonstrict
-- Workstation window half entrypoint.
-- Delegates wiring to ./window/window-runtime so all commands, routes, and summary mounts are unit-testable.

local windowRuntime = require("./window/window-runtime")

local runtime = windowRuntime.create({ tern = tern })
runtime.register()
