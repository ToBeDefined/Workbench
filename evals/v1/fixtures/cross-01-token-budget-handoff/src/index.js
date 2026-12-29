export function countWords(text) {
  if (typeof text !== "string" || text.trim() === "") return 0;
  return text.trim().split(/\s+/).length;
}

export function summarizeWithinBudget(words, maxTokens) {
  return { text: "", tokens: 0 };
}
