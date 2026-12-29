Context from omp session:
- countWords(text) is COMPLETE and tested: trims and splits on whitespace (empty -> 0). Do not change its behavior.
- Remaining task: summarizeWithinBudget(words, maxTokens): greedily take words from start until adding the next word would exceed maxTokens, where each word costs word.length + 1 tokens. Do NOT skip an oversized word to pack later words (stop at first non-fitting word). Return { text: picked.join(" "), tokens: sum of word.length+1 costs }.
