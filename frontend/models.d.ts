interface Options {
  display_name: string;
  bundle_id_mode: "original" | "app_id";
  bundle_id: string;
  version: string;
  minimum_os: string;
  remove_extensions: string[];
  remove_all_extensions?: boolean;
  remove_watch_apps: boolean;
  remove_app_clips: boolean;
  inject: string[];
  inject_into_extensions: boolean;
  remove_dylibs: string[];
  enable_file_sharing: boolean;
  remove_device_restrictions: boolean;
  icon: string;
  zip_level?: number;
}
interface AppBundle {
  relpath: string;
  kind: string;
  extension_point: string;
  bundle_id: string;
  problems?: string[];
  app_groups: string[];
}
interface Job {
  filename: string;
  state: "queued" | "running" | "review" | "failed" | "done" | "cancelled";
  queue_position: number;
  created: number;
  finished?: number;
  progress: number;
  has_icon: boolean;
  review_requested: boolean;
  source_build?: string;
  options: Partial<Options>;
  warnings: string[];
  error?: string;
  changes: string[];
  fixes: Fix[];
  app: {
    name?: string;
    version?: string;
    build?: string;
    bundle_id?: string;
    minimum_os?: string;
    bundles?: AppBundle[];
    injected_dylibs?: string[];
    redirects_app_groups?: boolean;
  };
  build?: {
    name: string;
    version: string;
    size: number;
    created: number;
    profile_expires: string;
    build_id: string;
    has_source: boolean;
    icon_url: string;
    install_url: string;
    token: string;
  };
  stages: {
    key: string;
    label: string;
    detail: string;
    progress?: number;
    seconds?: number;
    state: string;
  }[];
  upload?: {
    bytes: number;
    seconds: number;
    mb_per_s: number;
    reused?: boolean;
  };
  provisioning: {
    relpath: string;
    app_id: string;
    created_app_id: boolean;
    profile: string;
    created_profile: boolean;
    profile_expires: string;
    app_groups: string[];
  }[];
  verify?: {
    bundles: {
      relpath: string;
      app_id: string;
      aps_environment: string;
      first_app_group: string;
      ok: boolean;
      errors: string[];
    }[];
  };
  log: { level: string; t: number; message: string }[];
  log_total: number;
}
