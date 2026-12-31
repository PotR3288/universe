import { CpuMinerType, GpuMinerType } from '@app/types/events-payloads.ts';

/**
 * What a miner does with the donation setting.
 *
 * - `zero-supported`: 0% is a real opt-out and the miner reports the rate in force (xtminer, edgecase).
 * - `bundled-minimum`: the miner enforces a floor of its own, so 0% is not offered (the bundled xmrig).
 * - `not-configurable`: the miner takes no donation flag at all and keeps its own rate (lolMiner, TARI.Miner).
 */
export type DonationPolicy = 'zero-supported' | 'bundled-minimum' | 'not-configurable';

/** Most restrictive first: the dial has to be honest about the worst case it could start. */
const POLICY_STRICTNESS: DonationPolicy[] = ['not-configurable', 'bundled-minimum', 'zero-supported'];

export interface DonationInputs {
    cpuMinerType: CpuMinerType;
    /** The GPU miner the user has selected, if any was advertised on this machine. */
    gpuMinerType?: GpuMinerType;
    isCpuMining: boolean;
    isGpuMining: boolean;
    isGpuMiningEnabled: boolean;
}

export function cpuDonationPolicy(cpuMinerType: CpuMinerType): DonationPolicy {
    return cpuMinerType === CpuMinerType.Xtminer ? 'zero-supported' : 'bundled-minimum';
}

export function gpuDonationPolicy(gpuMinerType: GpuMinerType): DonationPolicy {
    return gpuMinerType === GpuMinerType.Edgecase ? 'zero-supported' : 'not-configurable';
}

/**
 * The policy that applies right now: whichever miner is actually mining decides. With nothing
 * mining, the strictest policy among the miners that could start next is used, so the dial never
 * offers 0% that one of them would silently ignore.
 */
export function activeDonationPolicy(inputs: DonationInputs): DonationPolicy {
    const { cpuMinerType, gpuMinerType, isCpuMining, isGpuMining, isGpuMiningEnabled } = inputs;

    if (isGpuMining && gpuMinerType) {
        return gpuDonationPolicy(gpuMinerType);
    }
    if (isCpuMining) {
        return cpuDonationPolicy(cpuMinerType);
    }

    const candidates: DonationPolicy[] = [cpuDonationPolicy(cpuMinerType)];
    if (isGpuMiningEnabled && gpuMinerType) {
        candidates.push(gpuDonationPolicy(gpuMinerType));
    }
    return candidates.reduce((worst, policy) =>
        POLICY_STRICTNESS.indexOf(policy) < POLICY_STRICTNESS.indexOf(worst) ? policy : worst
    );
}

/** The lowest percentage the dial may offer under this policy. */
export function donationFloor(policy: DonationPolicy): 0 | 1 {
    return policy === 'zero-supported' ? 0 : 1;
}
