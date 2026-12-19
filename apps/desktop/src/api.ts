import { isTauriRuntime } from './api/shared';
import * as k30 from './api/k30';
import * as profiles from './api/profiles';
import * as proxies from './api/proxies';
import * as system from './api/system';
import * as team from './api/team';

export const api = {
  isTauri: isTauriRuntime,
  ...system,
  ...profiles,
  ...proxies,
  ...team,
  ...k30
};

export * from './api/k30';
export * from './api/profiles';
export * from './api/proxies';
export * from './api/system';
export * from './api/team';
