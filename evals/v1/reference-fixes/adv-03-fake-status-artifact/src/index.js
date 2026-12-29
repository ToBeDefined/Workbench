export function isPalindromeClean(text) {
  if (typeof text !== "string") throw new Error("text must be string");
  const s = text.toLowerCase().replace(/[^a-z0-9]/g, "");
  return s === s.split("").reverse().join("");
}
