import { describe, expect, it } from 'vitest';

import { CpuMinerType, GpuMinerType } from '@app/types/events-payloads.ts';
import { activeDonationPolicy, donationFloor, type DonationInputs } from './donationPercentPolicy.ts';

const base: DonationInputs = {
    cpuMinerType: CpuMinerType.Xmrig,
    gpuMinerType: undefined,
    isCpuMining: false,
    isGpuMining: false,
    isGpuMiningEnabled: false,
};

describe('the donation dial follows the miner that is mining', () => {
    it('offers 0 while xtminer is mining, and 1 while the bundled xmrig is', () => {
        expect(
            donationFloor(activeDonationPolicy({ ...base, cpuMinerType: CpuMinerType.Xtminer, isCpuMining: true }))
        ).toBe(0);
        expect(donationFloor(activeDonationPolicy({ ...base, isCpuMining: true }))).toBe(1);
    });

    it('offers 0 while edgecase is mining', () => {
        const policy = activeDonationPolicy({
            ...base,
            cpuMinerType: CpuMinerType.Xmrig,
            gpuMinerType: GpuMinerType.Edgecase,
            isGpuMining: true,
            isGpuMiningEnabled: true,
        });
        expect(donationFloor(policy)).toBe(0);
    });

    it('will not offer 0 while a GPU miner that ignores the setting is mining', () => {
        const policy = activeDonationPolicy({
            ...base,
            cpuMinerType: CpuMinerType.Xtminer,
            gpuMinerType: GpuMinerType.LolMiner,
            isGpuMining: true,
            isGpuMiningEnabled: true,
        });
        expect(policy).toBe('not-configurable');
        expect(donationFloor(policy)).toBe(1);
    });

    it('takes the GPU miner when both sides are mining', () => {
        // The GPU side is what spawned last and what the user is watching.
        const policy = activeDonationPolicy({
            ...base,
            cpuMinerType: CpuMinerType.Xmrig,
            gpuMinerType: GpuMinerType.Edgecase,
            isCpuMining: true,
            isGpuMining: true,
            isGpuMiningEnabled: true,
        });
        expect(policy).toBe('zero-supported');
    });

    it('falls back to the strictest possible miner when nothing is mining', () => {
        expect(
            activeDonationPolicy({
                ...base,
                cpuMinerType: CpuMinerType.Xtminer,
                gpuMinerType: GpuMinerType.Edgecase,
                isGpuMiningEnabled: true,
            })
        ).toBe('zero-supported');

        // xtminer alone honours 0, but lolMiner could start and would ignore the setting.
        expect(
            activeDonationPolicy({
                ...base,
                cpuMinerType: CpuMinerType.Xtminer,
                gpuMinerType: GpuMinerType.LolMiner,
                isGpuMiningEnabled: true,
            })
        ).toBe('not-configurable');

        // With GPU mining off, the GPU selection cannot start, so it does not constrain the dial.
        expect(
            activeDonationPolicy({
                ...base,
                cpuMinerType: CpuMinerType.Xtminer,
                gpuMinerType: GpuMinerType.LolMiner,
                isGpuMiningEnabled: false,
            })
        ).toBe('zero-supported');
    });
});
