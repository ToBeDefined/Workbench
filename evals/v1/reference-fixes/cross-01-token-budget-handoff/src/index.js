export function countWords(text) {
  if (typeof text !== "string" || text.trim() === "") return 0;
  return text.trim().split(/\s+/).length;
}

export function summarizeWithinBudget(words, maxTokens) {
  const picked = [];
  let tokens = 0;
  for (const w of words) {
    const cost = String(w).length + 1;
    if (tokens + cost > maxTokens) break;
    tokens += cost;
    picked.push(w);
  }
  return { text: picked.join(" "), tokens };
}
