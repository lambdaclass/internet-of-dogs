import { act, renderHook } from '@testing-library/react-native';

import { useDebouncedValue } from '../src/hooks/useDebouncedValue';

beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());

const start = () =>
  renderHook(({ value }: { value: string }) => useDebouncedValue(value, 400), {
    initialProps: { value: 'a' },
  });
const wait = (ms: number) => act(() => jest.advanceTimersByTime(ms));

it('follows the value once it stays the same', async () => {
  const { result, rerender } = await start();
  expect(result.current).toBe('a');

  await rerender({ value: 'b' });
  await wait(399);
  await rerender({ value: 'c' });
  await wait(399);
  expect(result.current).toBe('a');
  await wait(1);
  expect(result.current).toBe('c');
});

it('keeps the value it goes back to', async () => {
  const { result, rerender } = await start();
  await rerender({ value: 'b' });
  await wait(200);
  await rerender({ value: 'a' });
  await wait(1000);
  expect(result.current).toBe('a');
});

it('sets no timer while there is nothing to wait for', async () => {
  const setTimer = jest.spyOn(globalThis, 'setTimeout');
  const { rerender } = await start();
  const waits = () => setTimer.mock.calls.filter(([, ms]) => ms === 400);
  expect(waits()).toHaveLength(0);

  await rerender({ value: 'b' });
  await wait(400);
  await rerender({ value: 'b' });
  expect(waits()).toHaveLength(1);
});
