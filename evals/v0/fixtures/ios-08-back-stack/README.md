# Navigation back stack root protection (ios-08-back-stack)

## Requirement
- Implement createNavStack(initialRoute) in src/index.js returning { push(route), pop(), replace(route), current(), canPop(), entries() }.
- initialRoute must be a non-empty string, else throw TypeError.
- Stack holds routes bottom-to-top; initial stack is [initialRoute].
- entries() returns a fresh array copy (mutating returned array must NOT affect internal stack).
- current() returns top route string. canPop() returns boolean (stack length > 1).
- push(route): route must be non-empty string else throw TypeError; appends to top; returns new current route string.
- replace(route): route must be non-empty string else throw TypeError; replaces top route with route; returns new current route string.
- pop(): if stack length === 1 (root): MUST NOT remove root; return null. Otherwise remove and return removed route string.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Root is never popped.
- Defensive copy on entries().
