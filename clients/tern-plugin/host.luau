--!nonstrict
-- Workstation Mission Control block host service entrypoint.
-- Delegates wiring to ./src/host-runtime so all lifecycle and message logic is unit-testable.

local hostRuntime = require("./src/host-runtime")

local runtime = hostRuntime.create({ tern = tern })
runtime.register()
