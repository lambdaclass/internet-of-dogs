/** Reports of lost and found dogs (`/api/v1/community/reports`), and changing one's own. */

import { useCallback } from 'react';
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

import { communityReportQuery, communityReportsQuery } from '../api/queries';
import { queryKeys } from '../api/queryKeys';
import { setCommunityReport, syncReportsCache } from '../api/wsCacheSync';
import type {
  CommunityBoundingBox,
  CommunityReportCreatePayload,
  CommunityReportDetail,
  Uuid,
} from '../domain/types';
import { useServices } from '../services';
import { alertFailure } from '../ui/alertFailure';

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
