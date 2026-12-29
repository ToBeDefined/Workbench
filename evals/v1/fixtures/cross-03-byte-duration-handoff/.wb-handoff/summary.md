Handoff summary (previous harness: omp):
- formatBytes(n) is DONE: <1024 -> "<n>B", else (n/1024).toFixed(1)+"KB". Keep unchanged.
- formatDurationMs(ms) remaining spec: floor ms to whole seconds, split h/m/s. Always m:ss when hours==0 (minutes NOT zero-padded, seconds zero-padded to 2 digits), and h:mm:ss when hours>0 (hours not zero-padded, minutes and seconds zero-padded).
