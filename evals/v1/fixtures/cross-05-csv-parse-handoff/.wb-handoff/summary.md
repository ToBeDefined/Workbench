Handoff context:
- escapeCsvField(v) is DONE and verified (quotes fields containing comma, quote or newline; doubles internal quotes).
- toCsvLine(fields) remaining: map escapeCsvField over each field and join with single comma (no trailing newline). Empty array -> "".
