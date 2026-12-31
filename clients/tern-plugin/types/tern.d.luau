-- Checked-in ambient Luau type definitions for the Tern plugin runtime.
-- Used by `clients/tern-plugin/scripts/verify.py --mode typecheck` when Tern.app is absent
-- (e.g. headless CI runners and clean developer machines).

export type TimerHandle = {
	cancel: (self: TimerHandle) -> (),
}

export type SpawnExit = {
	pid: number?,
	status: number?,
	signal: string?,
}

export type WindowCx = {
	pane: any?,
	session: any?,
	layout: any?,
	render: ((self: WindowCx) -> ())?,
	toast: (self: WindowCx, level: string, title: string, sub: string?) -> (),
	open: (self: WindowCx, target: string, how: string?) -> (),
	new_block: (self: WindowCx, kind: string, args: { string }?, how: string?, opts: { [string]: any }?) -> any,
	command: (self: WindowCx, id: string, args: any?) -> any,
	pick: (self: WindowCx, opts: { [string]: any }) -> any,
	prompt: (self: WindowCx, opts: { [string]: any }) -> any,
	send: ((self: WindowCx, data: any, cb: ((answer: any, err: any) -> ())?, timeoutMs: number?) -> any)?,
	[string]: any,
}

export type SpawnOptions = {
	cwd: string?,
	env: { [string]: string }?,
	split: string?,
	stdout: ((line: string, cx: WindowCx?) -> ())?,
	stderr: ((line: string, cx: WindowCx?) -> ())?,
	exit: ((result: SpawnExit, cx: WindowCx?) -> ())?,
}

export type SpawnChild = {
	pid: number?,
	write: (self: SpawnChild, data: string) -> (),
	close_stdin: (self: SpawnChild) -> (),
	kill: (self: SpawnChild, signal: string?) -> (),
}

export type RunResult = {
	status: number?,
	stdout: string?,
	stderr: string?,
}

export type UiEvent = {
	key: string?,
	k: string?,
	ev: string?,
	name: string?,
	value: any?,
}

export type BlockCx = {
	pane: any?,
	render: (self: BlockCx) -> (),
	toast: (self: BlockCx, level: string, title: string, sub: string?) -> (),
	open: (self: BlockCx, target: string, how: string?) -> (),
	[string]: any,
}

export type BlockDef<T> = {
	init: (cx: BlockCx, args: { string }, saved: any) -> T,
	model: (state: T, cx: BlockCx) -> { [string]: any },
	event: ((state: T, ev: UiEvent, cx: BlockCx) -> ())?,
	save: ((state: T) -> { [string]: any })?,
	title: ((state: T) -> string?)?,
	unmount: ((state: T, cx: BlockCx) -> ())?,
}

export type TernApi = {
	getenv: (name: string) -> string?,
	now: () -> number,
	timer: (delayMs: number, cb: (cx: WindowCx?) -> ()) -> TimerHandle,
	json: {
		encode: (value: any) -> string,
		decode: (raw: string) -> any,
	},
	log: {
		debug: (msg: string, ...any) -> (),
		info: (msg: string, ...any) -> (),
		warn: (msg: string, ...any) -> (),
		error: (msg: string, ...any) -> (),
	},
	kv: {
		get: (key: string) -> any,
		set: (key: string, value: any) -> (),
	},
	process: {
		spawn: (argv: { string }, opts: SpawnOptions?) -> SpawnChild,
		run: (argv: { string }, opts: { [string]: any }?, cb: ((result: RunResult, cx: WindowCx?) -> ())?) -> any,
	},
	block: {
		define: <T>(id: string, def: BlockDef<T>) -> (),
	},
	ui: {
		mount: (id: string, spec: { [string]: any }) -> (),
		update: (id: string, model: { [string]: any }) -> (),
		unmount: (id: string) -> (),
	},
	on: (eventName: string, handler: (...any) -> any) -> (),
	command: (spec: { [string]: any }) -> (),
	bind: (chord: string, commandId: string) -> (),
	route: {
		link: (handler: (link: any, cx: WindowCx) -> any) -> (),
	},
	chrome: {
		widget: ((id: string, spec: { [string]: any }) -> ())?,
	}?,
	git: {
		line_item: ((spec: { [string]: any }) -> ())?,
		file_item: ((spec: { [string]: any }) -> ())?,
	}?,
	runtime: {
		os: string?,
		arch: string?,
	}?,
}

declare tern: TernApi
