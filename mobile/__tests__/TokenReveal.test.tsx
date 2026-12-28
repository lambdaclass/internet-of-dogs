/** Copying a new collar token. The screens that show one test the rest. */

import React from 'react';
import Clipboard from '@react-native-clipboard/clipboard';
import { act, render, screen, userEvent } from '@testing-library/react-native';

import { TokenReveal } from '../src/components/device/TokenReveal';
import { DEVICE_TOKEN } from '../test-utils/fixtures';

const copy = Clipboard.setString as jest.Mock;

beforeEach(() => {
  jest.useFakeTimers();
  copy.mockClear();
});
afterEach(() => jest.useRealTimers());

const elapse = (ms: number) =>
  act(async () => {
    jest.advanceTimersByTime(ms);
  });

it('says that it was copied for a moment, and can copy it again', async () => {
  const user = userEvent.setup({ advanceTimers: jest.advanceTimersByTime });
  await render(<TokenReveal token={DEVICE_TOKEN} onDone={() => {}} />);
  const button = () => screen.getByTestId('copy-token');
  expect(button()).toHaveTextContent('Copy token');
  expect(copy).not.toHaveBeenCalled();

  await user.press(button());
  expect(copy.mock.calls).toEqual([[DEVICE_TOKEN]]);
  expect(button()).toHaveTextContent('Copied');
  expect(button()).toBeEnabled();

  await elapse(2000);
  expect(button()).toHaveTextContent('Copy token');
  await user.press(button());
  expect(copy).toHaveBeenCalledTimes(2);
  expect(button()).toHaveTextContent('Copied');
});

it('leaves no timer behind when it is closed', async () => {
  const user = userEvent.setup({ advanceTimers: jest.advanceTimersByTime });
  await render(<TokenReveal token={DEVICE_TOKEN} onDone={() => {}} />);
  const idle = jest.getTimerCount();
  await user.press(screen.getByTestId('copy-token'));
  await screen.unmount();
  expect(jest.getTimerCount()).toBeLessThanOrEqual(idle);
});
