/**
 * @vitest-environment jsdom
 */
/**
 * Tests for setDonationPercent against the real store.
 *
 * The dial offers 0-5%, so anything outside that range has to be clamped before it reaches the
 * backend, and a rejected write must not leave the UI claiming a value the miner never got.
 */
import { beforeEach, describe, it, expect, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

import { setDonationPercent } from './appConfigStoreActions.ts';
import { useConfigMiningStore } from '../useAppConfigStore.ts';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: vi.fn(() => ({ listen: vi.fn(), onCloseRequested: vi.fn() })),
}));
vi.mock('./appStateStoreActions.ts', () => ({ setError: vi.fn() }));

const mockedInvoke = vi.mocked(invoke);

describe('setDonationPercent', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockedInvoke.mockResolvedValue(undefined);
        useConfigMiningStore.setState({ donation_percent: 1 });
    });

    it('persists a value the dial offers', async () => {
        await setDonationPercent(3);

        expect(mockedInvoke).toHaveBeenCalledWith('set_donation_percent', { percent: 3 });
        expect(useConfigMiningStore.getState().donation_percent).toBe(3);
    });

    it('clamps to the range the dial offers', async () => {
        await setDonationPercent(30);
        expect(mockedInvoke).toHaveBeenLastCalledWith('set_donation_percent', { percent: 5 });

        await setDonationPercent(-2);
        expect(mockedInvoke).toHaveBeenLastCalledWith('set_donation_percent', { percent: 0 });
    });

    it('leaves the stored value alone when nothing changed', async () => {
        await setDonationPercent(1);

        expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it('puts the previous value back when the backend refuses', async () => {
        mockedInvoke.mockRejectedValue(new Error('write failed'));

        await setDonationPercent(4);

        expect(useConfigMiningStore.getState().donation_percent).toBe(1);
    });
});
