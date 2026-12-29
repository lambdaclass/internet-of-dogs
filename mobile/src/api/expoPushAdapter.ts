/**
 * The `PushAdapter` over `expo-notifications`, whose tokens the backend
 * expects (`provider: "expo"`). The library is a parameter, described by the
 * part of it that is used, so that tests can pass a fake; `../services.tsx`
 * passes the real one, which TypeScript checks against `ExpoNotifications`.
 */

import type {
  PushAdapter,
  PushChannel,
  PushPermission,
} from './pushNotifications';

interface ExpoPermission {
  granted: boolean;
  status: string;
  ios?: { status: number };
}

interface ExpoNotificationResponse {
  notification: {
    request: {
      identifier: string;
      content: { data?: unknown };
    };
  };
}

/** The part of `import * as Notifications from 'expo-notifications'` used here. */
export interface ExpoNotifications {
  setNotificationChannelAsync(
    channelId: string,
    channel: { name: string; importance: number },
  ): Promise<unknown>;
  getPermissionsAsync(): Promise<ExpoPermission>;
  requestPermissionsAsync(): Promise<ExpoPermission>;
  getExpoPushTokenAsync(options: {
    projectId: string;
  }): Promise<{ data: string }>;
  getLastNotificationResponse(): ExpoNotificationResponse | null;
  clearLastNotificationResponse(): void;
  addNotificationResponseReceivedListener(
    listener: (response: ExpoNotificationResponse) => void,
  ): { remove(): void };
}

/** `Notifications.AndroidImportance`. */
const IMPORTANCE: Record<PushChannel['importance'], number> = {
  default: 5,
  high: 6,
};

/** `Notifications.IosAuthorizationStatus.PROVISIONAL`: delivered quietly. */
const IOS_PROVISIONAL = 3;

function permissionOf(response: ExpoPermission): PushPermission {
  if (response.granted || response.ios?.status === IOS_PROVISIONAL) {
    return 'granted';
  }
  return response.status === 'undetermined' ? 'undetermined' : 'denied';
}

export function createExpoPushAdapter(
  notifications: ExpoNotifications,
  /** The EAS project the push credentials belong to. */
  { projectId }: { projectId: string },
): PushAdapter {
  return {
    isAvailable: async () => true,
    createChannel: async ({ id, name, importance }) => {
      await notifications.setNotificationChannelAsync(id, {
        name,
        importance: IMPORTANCE[importance],
      });
    },
    getPermission: async () =>
      permissionOf(await notifications.getPermissionsAsync()),
    requestPermission: async () =>
      permissionOf(await notifications.requestPermissionsAsync()),
    getToken: async () =>
      (await notifications.getExpoPushTokenAsync({ projectId })).data,
    onTap: listener => {
      // The tap that launched the app is read, and may be reported as well.
      let handled: string | null = null;
      const handle = ({ notification }: ExpoNotificationResponse) => {
        const { identifier, content } = notification.request;
        if (identifier === handled) {
          return;
        }
        handled = identifier;
        notifications.clearLastNotificationResponse();
        listener(content.data);
      };
      const subscription =
        notifications.addNotificationResponseReceivedListener(handle);
      const launch = notifications.getLastNotificationResponse();
      if (launch !== null) {
        handle(launch);
      }
      return () => subscription.remove();
    },
  };
}
