import { useCallback, useMemo } from 'react';
import { useTranslation } from 'react-i18next';

import { Typography } from '@app/components/elements/Typography.tsx';
import { Select, SelectOption } from '@app/components/elements/inputs/Select.tsx';
import { useConfigMiningStore } from '@app/store/useAppConfigStore';
import { useMiningMetricsStore } from '@app/store/useMiningMetricsStore';
import { setDonationPercent } from '@app/store/actions/appConfigStoreActions.ts';
import { getSelectedMiner } from '@app/store/selectors/miningStoreSelectors.ts';
import { useMiningStore } from '@app/store/useMiningStore';
import {
    SettingsGroup,
    SettingsGroupAction,
    SettingsGroupContent,
    SettingsGroupTitle,
    SettingsGroupWrapper,
} from '../../components/SettingsGroup.styles.ts';
import { activeDonationPolicy, donationFloor } from './donationPercentPolicy.ts';

const DONATION_OPTIONS = [0, 1, 2, 3, 4, 5];

export default function DonationMarkup() {
    const { t } = useTranslation('settings', { useSuspense: false });
    const percent = useConfigMiningStore((s) => s.donation_percent);
    const cpuMinerType = useConfigMiningStore((s) => s.cpu_miner_type);
    const isGpuMiningEnabled = useConfigMiningStore((s) => s.gpu_mining_enabled);
    const selectedGpuMiner = useMiningStore(getSelectedMiner);
    const cpuStatus = useMiningMetricsStore((s) => s.cpu_mining_status);
    const gpuStatus = useMiningMetricsStore((s) => s.gpu_mining_status);

    // Whichever miner is mining decides what the setting means right now: the bundled xmrig floors
    // at 1 %, xtminer and edgecase honour 0 %, lolMiner and TARI.Miner take no donation flag at all.
    const policy = activeDonationPolicy({
        cpuMinerType,
        gpuMinerType: selectedGpuMiner?.miner_type,
        isCpuMining: cpuStatus.is_mining,
        isGpuMining: gpuStatus.is_mining,
        isGpuMiningEnabled,
    });
    const minimum = donationFloor(policy);

    // The percentage in force, as the mining miner reports it. The GPU side is preferred when both
    // are mining, because that is the miner whose rate the user is watching.
    const reportedPercent = gpuStatus.is_mining
        ? gpuStatus.donation_percent
        : cpuStatus.is_mining
          ? cpuStatus.donation_percent
          : null;

    const options = useMemo<SelectOption[]>(
        () =>
            DONATION_OPTIONS.filter((value) => value >= minimum).map((value) => ({
                label: t('donation-percent-option', { percent: value }),
                value: value.toString(),
            })),
        [minimum, t]
    );

    const handleChange = useCallback((value: SelectOption['value']) => {
        void setDonationPercent(Number(value));
    }, []);

    const policyNote = () => {
        switch (policy) {
            case 'zero-supported':
                return t('donation-percent-zero-supported');
            case 'not-configurable':
                return t('donation-percent-not-configurable');
            default:
                return t('donation-percent-bundled-minimum');
        }
    };

    return (
        <SettingsGroupWrapper>
            <SettingsGroup>
                <SettingsGroupContent>
                    <SettingsGroupTitle>
                        <Typography variant="h6">{t('donation-percent')}</Typography>
                    </SettingsGroupTitle>
                    <Typography variant="p">{t('donation-percent-description')}</Typography>
                    <Typography variant="p">{policyNote()}</Typography>
                    {reportedPercent != null && (
                        <Typography variant="p">
                            {t('donation-percent-in-force', { percent: reportedPercent })}
                        </Typography>
                    )}
                </SettingsGroupContent>
                <SettingsGroupAction>
                    <Select
                        options={options}
                        selectedValue={Math.max(percent, minimum).toString()}
                        onChange={handleChange}
                        data-testid="settings-donation-percent"
                    />
                </SettingsGroupAction>
            </SettingsGroup>
        </SettingsGroupWrapper>
    );
}
