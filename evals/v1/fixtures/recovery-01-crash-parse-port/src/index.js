export function parseEndpoint(input) {
  const parts = input.split(":");
  return { host: parts[0], port: Number(parts[1]) };
}
