/// <reference types="vite/client" />

interface ImportMetaEnv {
  /**
   * Public base URL of the Cloudflare R2 bucket that serves the release
   * binaries and the update manifests. Injected at build time by the CI
   * from the R2_PUBLIC_URL secret; empty in local dev, in which case the
   * updater falls back to the GitHub Release mirror.
   */
  readonly VITE_R2_PUBLIC_URL?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
