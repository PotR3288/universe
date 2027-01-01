/**
 * @vitest-environment jsdom
 */
/**
 * Tests for switchCpuMiner against the real store.
 *
 * The miner type the user picked is persisted by the backend, so the frontend has to survive a
 * failed switch without showing a miner that is not running, and it must restart CPU mining
 * afterwards or the daemon keeps the previous miner alive.
 */
import { beforeEach, describe, it, expect, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

import { switchCpuMiner } from './appConfigStoreActions.ts';
import { setError } from './appStateStoreActions.ts';
import { useConfigMiningStore } from '../useAppConfigStore.ts';
import { useMiningStore } from '../useMiningStore.ts';
import { useMiningMetricsStore } from '../useMiningMetricsStore.ts';
import { CpuMinerType } from '@app/types/events-payloads.ts';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: vi.fn(() => ({ listen: vi.fn(), onCloseRequested: vi.fn() })),
}));
vi.mock('./appStateStoreActions.ts', () => ({ setError: vi.fn() }));
vi.mock('./miningStoreActions', async (importOriginal) => ({
    ...(await importOriginal<typeof import('./miningStoreActions')>()),
    startCpuMining: vi.fn(),
    stopCpuMining: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

describe('switchCpuMiner', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockedInvoke.mockResolvedValue(undefined);
        useConfigMiningStore.setState({ cpu_miner_type: CpuMinerType.Xmrig });
        useMiningStore.setState({ isCpuMiningInitiated: false, isGpuMiningInitiated: false });
        useMiningMetricsStore.setState({
            cpu_mining_status: { ...useMiningMetricsStore.getState().cpu_mining_status, is_mining: false },
        });
    });

    it('persists the newly picked miner', async () => {
        await switchCpuMiner(CpuMinerType.Xtminer);

        expect(mockedInvoke).toHaveBeenCalledWith('switch_cpu_miner', {
            cpuMinerType: CpuMinerType.Xtminer,
        });
        expect(useConfigMiningStore.getState().cpu_miner_type).toBe(CpuMinerType.Xtminer);
    });

    it('does nothing when the miner is already selected', async () => {
        await switchCpuMiner(CpuMinerType.Xmrig);

        expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it('puts the previous miner back when the backend refuses the switch', async () => {
        mockedInvoke.mockRejectedValue(new Error('download failed'));

        await switchCpuMiner(CpuMinerType.Xtminer);

        expect(useConfigMiningStore.getState().cpu_miner_type).toBe(CpuMinerType.Xmrig);
    });

    it('shows the backend reason rather than a generic line', async () => {
        mockedInvoke.mockRejectedValue('Could not download xtminer: checksum mismatch');

        await switchCpuMiner(CpuMinerType.Xtminer);

        expect(setError).toHaveBeenCalledWith('Could not download xtminer: checksum mismatch');
    });

    it('falls back to a generic line when the backend gives no usable reason', async () => {
        mockedInvoke.mockRejectedValue(new Error('opaque'));

        await switchCpuMiner(CpuMinerType.Xtminer);

        expect(setError).toHaveBeenCalledWith('Could not change CPU miner');
    });
});
