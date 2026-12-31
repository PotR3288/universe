import { useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import * as m from 'motion/react-m';
import styled from 'styled-components';

import { Typography } from '@app/components/elements/Typography.tsx';
import { useConfigMiningStore } from '@app/store/useAppConfigStore';
import { switchCpuMiner } from '@app/store/actions/appConfigStoreActions.ts';
import { CpuMinerType } from '@app/types/events-payloads.ts';
import { SettingsGroupContent, SettingsGroupTitle, SettingsGroupWrapper } from '../../components/SettingsGroup.styles';
import { CpuMinerSelect } from './components/CpuMinerSelect.tsx';

const Wrapper = styled(m.div)`
    width: 100%;
    display: flex;
    position: relative;
`;

const AVAILABLE_MINERS = [CpuMinerType.Xmrig, CpuMinerType.Xtminer];

export default function CpuMiners() {
    const { t } = useTranslation('settings', { useSuspense: false });
    const selectedMiner = useConfigMiningStore((s) => s.cpu_miner_type);

    const handleMinerChange = useCallback(async (value: CpuMinerType) => {
        await switchCpuMiner(value);
    }, []);

    return (
        <SettingsGroupWrapper>
            <SettingsGroupTitle>
                <Typography variant="h6">{t('cpu-miners')}</Typography>
            </SettingsGroupTitle>
            <SettingsGroupContent>
                <Wrapper>
                    <CpuMinerSelect
                        miners={AVAILABLE_MINERS}
                        selectedMiner={selectedMiner}
                        onChange={handleMinerChange}
                    />
                </Wrapper>
            </SettingsGroupContent>
        </SettingsGroupWrapper>
    );
}
