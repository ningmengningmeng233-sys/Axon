// The public Windows lite artifact always has a hard limit, including legacy L3 builds.
export function liteSizePolicy(argv, env, maxBytes) {
  const publicDistAudit = argv.includes('--public-dist') ||
    env.VITE_PUBLIC_DIST === '1' || env.VITE_PUBLIC_DIST === 'true';
  const privateOverride = !publicDistAudit &&
    (argv.includes('--allow-l3-size') || env.ALLOW_L3_SIZE === '1');
  return {
    publicDistAudit,
    privateOverride,
    accepts: (bytes) => Number.isSafeInteger(bytes) && bytes > 0 &&
      (bytes <= maxBytes || privateOverride),
  };
}
