import { useCallback, useMemo } from 'react';
import { useTranslation } from 'react-i18next';

import { Typography } from '@app/components/elements/Typography.tsx';
import { Select, SelectOption } from '@app/components/elements/inputs/Select.tsx';
import { useConfigMiningStore } from '@app/store/useAppConfigStore';
import { useMiningMetricsStore } from '@app/store/useMiningMetricsStore';
import { setDonationPercent } from '@app/store/actions/appConfigStoreActions.ts';
import { CpuMinerType } from '@app/types/events-payloads.ts';
import {
    SettingsGroup,
    SettingsGroupAction,
    SettingsGroupContent,
    SettingsGroupTitle,
    SettingsGroupWrapper,
} from '../../components/SettingsGroup.styles.ts';

const DONATION_OPTIONS = [0, 1, 2, 3, 4, 5];
/// The bundled worker enforces a 1% minimum of its own; zero is not an off switch there.
const BUNDLED_MINIMUM_PERCENT = 1;

export default function DonationMarkup() {
    const { t } = useTranslation('settings', { useSuspense: false });
    const percent = useConfigMiningStore((s) => s.donation_percent);
    const cpuMinerType = useConfigMiningStore((s) => s.cpu_miner_type);
    const reportedPercent = useMiningMetricsStore((s) => s.cpu_mining_status.donation_percent);
    const isMining = useMiningMetricsStore((s) => s.cpu_mining_status.is_mining);

    const minimum = cpuMinerType === CpuMinerType.Xmrig ? BUNDLED_MINIMUM_PERCENT : 0;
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

    return (
        <SettingsGroupWrapper>
            <SettingsGroup>
                <SettingsGroupContent>
                    <SettingsGroupTitle>
                        <Typography variant="h6">{t('donation-percent')}</Typography>
                    </SettingsGroupTitle>
                    <Typography variant="p">{t('donation-percent-description')}</Typography>
                    {cpuMinerType === CpuMinerType.Xtminer ? (
                        <Typography variant="p">{t('donation-percent-xtminer-disclaimer')}</Typography>
                    ) : (
                        <Typography variant="p">{t('donation-percent-bundled-minimum')}</Typography>
                    )}
                    {isMining && reportedPercent != null && (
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
