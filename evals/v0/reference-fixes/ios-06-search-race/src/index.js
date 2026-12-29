export function createSearchController(fetchFn) {
  let latest = [];
  let seq = 0;
  return {
    currentResults() { return latest; },
    async search(query) {
      if (query === '') {
        seq += 1;
        latest = [];
        return { query: '', stale: false, results: [] };
      }
      const mySeq = ++seq;
      const data = await fetchFn(query);
      if (mySeq !== seq) return { query, stale: true, results: data };
      latest = data;
      return { query, stale: false, results: data };
    },
  };
}
