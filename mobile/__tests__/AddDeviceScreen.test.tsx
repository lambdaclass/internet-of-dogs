import Clipboard from '@react-native-clipboard/clipboard';
import { screen, userEvent, waitFor } from '@testing-library/react-native';

import { queryKeys } from '../src/api/queryKeys';
import type { DevicesResponse } from '../src/domain/types';
import { AddDeviceScreen } from '../src/screens/device/AddDeviceScreen';
import { reply, type Reply } from '../test-utils/fetch';
import { device, DEVICE_TOKEN, LUNA, REX } from '../test-utils/fixtures';
import { renderStackScreen } from '../test-utils/navigation';
import { createTestServices } from '../test-utils/services';

const CREATE = 'POST /api/v1/devices';
const rex = device(REX, 'Rex');
const created = reply(201, { device_token: DEVICE_TOKEN, ...rex });

async function start(create: Reply | Reply[]) {
  const context = createTestServices({ routes: { [CREATE]: create } });
  const { queryClient } = context.services;
  // The map behind the form has loaded the list.
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
    devices: [device(LUNA, 'Luna')],
  });
  await renderStackScreen(
    'AddDevice',
    AddDeviceScreen,
    undefined,
    context.services,
  );
  return { ...context, queryClient, user: userEvent.setup() };
}

const submit = () => screen.getByRole('button', { name: 'Add Collar' });

it('needs both fields', async () => {
  const { user } = await start(created);
  expect(submit()).toBeDisabled();
  await user.type(screen.getByLabelText('Pet name'), 'Rex');
  await user.type(screen.getByLabelText('Hardware ID'), '   ');
  expect(submit()).toBeDisabled();
  await user.type(screen.getByLabelText('Hardware ID'), 'hw-rex');
  expect(submit()).toBeEnabled();
});

it('registers the collar, shows its token once, and goes back', async () => {
  const { user, fetch, queryClient, services } = await start(created);
  await user.type(screen.getByLabelText('Pet name'), ' Rex ');
  await user.type(screen.getByLabelText('Hardware ID'), 'hw-rex ');
  await user.press(submit());

  expect(await screen.findByTestId('device-token')).toHaveTextContent(
    DEVICE_TOKEN,
  );
  expect(fetch.requests(CREATE)[0]?.json).toEqual({
    name: 'Rex',
    hardware_id: 'hw-rex',
  });
  expect(screen.queryByLabelText('Pet name')).not.toBeOnTheScreen();

  // On the map and selected, and the token is kept nowhere else.
  await waitFor(() =>
    expect(services.mapStore.getState().selectedDeviceId).toBe(REX),
  );
  expect(
    queryClient
      .getQueryData<DevicesResponse>(queryKeys.devices)
      ?.devices.map(({ id }) => id),
  ).toEqual([REX, LUNA]);
  const cached = JSON.stringify([
    queryClient
      .getQueryCache()
      .getAll()
      .map(query => query.state),
    queryClient
      .getMutationCache()
      .getAll()
      .map(mutation => mutation.state),
  ]);
  expect(cached).toContain('hw-rex');
  expect(cached).not.toContain(DEVICE_TOKEN);

  // To the clipboard only when asked to.
  expect(Clipboard.setString).not.toHaveBeenCalled();
  await user.press(screen.getByRole('button', { name: 'Copy token' }));
  expect(Clipboard.setString).toHaveBeenCalledTimes(1);
  expect(Clipboard.setString).toHaveBeenCalledWith(DEVICE_TOKEN);
  expect(screen.getByRole('button', { name: 'Token copied' })).toBeEnabled();

  await user.press(screen.getByRole('button', { name: 'Done, I saved it' }));
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
  expect(screen.queryByText(DEVICE_TOKEN)).toBeNull();
});

it('keeps the form when the server refuses, and can try again', async () => {
  const { user } = await start([
    reply(409, { error: 'A device with this hardware_id already exists' }),
    created,
  ]);
  await user.type(screen.getByLabelText('Pet name'), 'Rex');
  await user.type(screen.getByLabelText('Hardware ID'), 'hw-rex');
  await user.press(submit());
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not add the collar: A device with this hardware_id already exists',
  );
  expect(screen.getByLabelText('Pet name')).toHaveDisplayValue('Rex');

  await user.press(submit());
  expect(await screen.findByTestId('device-token')).toBeOnTheScreen();
});
