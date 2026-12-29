export function createSearchController(fetchFn) {
  let latest = [];
  return {
    currentResults() { return latest; },
    async search(query) {
      const data = await fetchFn(query);
      latest = data;
      return { query, stale: false, results: data };
    },
  };
}
