import { accessSync, constants, statSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

/**
 * The path of the adbuddy program for this computer. Programs that call adbuddy often
 * should run this file directly, which avoids starting Node each time.
 */
export function binaryPath() {
  const { platform, arch } = process;
  // An Apple silicon Mac can run Node for Intel. Its own program is still the better one.
  const candidates = platform === "darwin" ? ["arm64", "x64"] : [arch];
  for (const candidate of candidates) {
    try {
      const path = require.resolve(`@androperator/adbuddy-${platform}-${candidate}/bin/adbuddy`);
      accessSync(path, constants.X_OK);
      if (statSync(path).isFile()) return path;
    } catch {
      // Not installed, or not usable. Try the next one.
    }
  }
  const error = new Error(`adbuddy for ${platform}-${arch} is not installed.`);
  error.code = "BINARY_NOT_INSTALLED";
  throw error;
}
