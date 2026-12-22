/** Alerts for people: their type's name and the order of the inbox. Pure. */

import type { Alert, AlertType } from './types';

/** The wording of the push notification titles (`DeliveryWorker.expo_title/1`). */
const ALERT_TYPE_LABELS: Record<AlertType, string> = {
  exited_safe_zone: 'Left safe zone',
  entered_safe_zone: 'Entered safe zone',
  low_battery: 'Low battery',
  critical_battery: 'Critical battery',
};

/** `Left safe zone`; a type this version does not know (`lost_pet`) as `Lost pet`. */
export function formatAlertType(type: string): string {
  const known: Partial<Record<string, string>> = ALERT_TYPE_LABELS;
  const words = type.replace(/_/g, ' ');
  return known[type] ?? words.charAt(0).toUpperCase() + words.slice(1);
}

/** Newest first, like `GET .../alerts` (`recorded_at DESC, created_at DESC`). */
export function compareAlerts(a: Alert, b: Alert): number {
  return (
    Date.parse(b.recorded_at) - Date.parse(a.recorded_at) ||
    Date.parse(b.created_at) - Date.parse(a.created_at)
  );
}
