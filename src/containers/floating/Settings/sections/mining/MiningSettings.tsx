import CpuMiningMarkup from './CpuMiningMarkup.tsx';
import CpuMiners from './CpuMiners.tsx';
import DonationMarkup from './DonationMarkup.tsx';
import GpuMiningMarkup from './GpuMiningMarkup.tsx';
import MineOnStartMarkup from './MineOnStartMarkup.tsx';
import GpuDevices from './GpuDevices.tsx';
import GpuMiners from './GpuMiners.tsx';
import PauseOnBatteryModeMarkup from './PauseOnBatteryMode.tsx';

export const MiningSettings = () => {
    return (
        <>
            <CpuMiningMarkup />
            <CpuMiners />
            <DonationMarkup />
            <GpuMiningMarkup />
            <GpuMiners />
            <GpuDevices />
            <MineOnStartMarkup />
            <PauseOnBatteryModeMarkup />
        </>
    );
};
