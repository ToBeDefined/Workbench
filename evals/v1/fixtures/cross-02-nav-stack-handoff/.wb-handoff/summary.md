Handoff from prior harness session:
- createNavStack(initial) push and peek and size are DONE and verified.
- Remaining: pop() must remove and ignore returning the popped item; instead it returns the NEW top route after removal (or null when stack becomes empty / already empty). Never throw on empty pop.
