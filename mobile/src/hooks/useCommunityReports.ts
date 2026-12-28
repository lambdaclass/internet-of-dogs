/** Reports of lost and found dogs (`/api/v1/community/reports`), and changing one's own. */

import { useCallback } from 'react';
import { Alert } from 'react-native';
import { useFocusEffect } from '@react-navigation/native';
import {
  keepPreviousData,
  skipToken,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';
import { useStore } from 'zustand';

import { ApiError } from '../api/client';
import { communityReportQuery, communityReportsQuery } from '../api/queries';
import { queryKeys } from '../api/queryKeys';
import { setCommunityReport, syncReportsCache } from '../api/wsCacheSync';
import type {
  CommunityBoundingBox,
  CommunityReportCreatePayload,
  CommunityReportDetail,
  CommunityReportPatch,
  CommunityReportUpdate,
  CommunityReportUpdatePayload,
  Uuid,
} from '../domain/types';
import { useServices } from '../services';
import { alertFailure, describePostError } from '../ui/alertFailure';

/** The active reports in the visible part of the map, like `useCommunityPets`. */
export function useCommunityReports(
  areas: CommunityBoundingBox[] | null,
  lostOnly: boolean,
) {
  const { api } = useServices();
  const query = communityReportsQuery(api, {
    kind: lostOnly ? 'lost' : null,
    areas: areas ?? [],
  });
  return useQuery({
    ...query,
    queryFn: areas === null ? skipToken : query.queryFn,
    placeholderData: keepPreviousData,
  });
}

/** One report, with its contact details and updates. */
export function useCommunityReport(reportId: Uuid) {
  const { api } = useServices();
  return useQuery(communityReportQuery(api, reportId));
}

/**
 * Keeps the loaded reports current while the screen is focused. The account's
 * own socket says nothing about them: they have a public feed.
 */
export function useReportsFeed(): void {
  const { authStore, reportsSocket } = useServices();
  const queryClient = useQueryClient();
  const token = useStore(authStore, state => state.token);
  useFocusEffect(
    useCallback(() => {
      if (token === null) {
        return undefined;
      }
      const unsubscribe = syncReportsCache(reportsSocket, queryClient);
      reportsSocket.connect(token);
      return () => {
        unsubscribe();
        reportsSocket.disconnect();
      };
    }, [token, reportsSocket, queryClient]),
  );
}

/** Show at once what the server answered; the feed would say it too, if connected. */
function applyReport(
  queryClient: QueryClient,
  report: CommunityReportDetail,
): void {
  setCommunityReport(queryClient, report);
  queryClient.setQueryData<CommunityReportDetail>(
    queryKeys.communityReport(report.id),
    report,
  );
}

export function useCreateCommunityReport() {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (payload: CommunityReportCreatePayload) =>
      api.createCommunityReport(payload),
    onSuccess: ({ report }) => applyReport(queryClient, report),
  });
}

/** Take one's own report off the map: the dog is back home. */
export function useResolveCommunityReport(reportId: Uuid) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.resolveCommunityReport(reportId),
    onSuccess: ({ report }) => applyReport(queryClient, report),
    onError: error => alertFailure('Could not mark the dog as reunited', error),
  });
}

/** Unless the feed was faster, and the report has it already. */
function applyUpdate(
  queryClient: QueryClient,
  reportId: Uuid,
  update: CommunityReportUpdate,
): void {
  queryClient.setQueryData<CommunityReportDetail>(
    queryKeys.communityReport(reportId),
    report =>
      report === undefined || report.updates.some(({ id }) => id === update.id)
        ? report
        : {
            ...report,
            update_count: report.update_count + 1,
            updates: [...report.updates, update],
          },
  );
}

/**
 * The server says that the report is over (`409`) or gone (`404`): the map
 * should not show it any more either. Nothing announces one that expired.
 */
function dropIfOver(
  queryClient: QueryClient,
  reportId: Uuid,
  error: unknown,
): void {
  if (
    error instanceof ApiError &&
    (error.status === 409 || error.status === 404)
  ) {
    queryClient.invalidateQueries({
      queryKey: queryKeys.communityReportsScope,
    });
    queryClient.invalidateQueries({
      queryKey: queryKeys.communityReport(reportId),
    });
  }
}

/** Change one's own report. The form says why it could not be saved. */
export function useUpdateCommunityReport() {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      reportId,
      patch,
    }: {
      reportId: Uuid;
      patch: CommunityReportPatch;
    }) => api.updateCommunityReport(reportId, patch),
    onSuccess: ({ report }) => applyReport(queryClient, report),
    onError: (error, { reportId }) => dropIfOver(queryClient, reportId, error),
  });
}

/** Add a comment or a sighting to a report. */
export function useAddCommunityReportUpdate(reportId: Uuid) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (payload: CommunityReportUpdatePayload) =>
      api.addCommunityReportUpdate(reportId, payload),
    onSuccess: ({ update }) => applyUpdate(queryClient, reportId, update),
    onError: (error, { kind }) => {
      alertFailure(`Could not post your ${kind}`, error, describePostError);
      dropIfOver(queryClient, reportId, error);
    },
  });
}

/** Ask the platform admins to look at a report. */
export function useFlagCommunityReport(reportId: Uuid) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.flagCommunityReport(reportId),
    onSuccess: () =>
      Alert.alert('Thank you', 'An administrator will review this report.'),
    onError: error => {
      alertFailure('Could not flag the report', error, describePostError);
      dropIfOver(queryClient, reportId, error);
    },
  });
}
