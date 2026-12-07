export function canonicalizeJson(value: unknown, isRoot?: boolean): string;
export function signRemoteConfigObject(
  obj: Record<string, unknown>,
  privateKeyPem: string,
): Record<string, unknown>;
export function verifyRemoteConfigObject(
  obj: Record<string, unknown>,
  publicKeyInput: string,
): boolean;
