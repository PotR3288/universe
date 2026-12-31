import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { HiOutlineSelector } from 'react-icons/hi';
import {
    autoUpdate,
    offset,
    useClick,
    useDismiss,
    useFloating,
    useInteractions,
    useRole,
    useListNavigation,
    FloatingFocusManager,
} from '@floating-ui/react';

import { Typography } from '@app/components/elements/Typography.tsx';
import CheckSvg from '@app/components/svgs/CheckSvg.tsx';
import { CpuMinerType } from '@app/types/events-payloads.ts';
import {
    Wrapper,
    TriggerWrapper,
    TriggerContent,
    TriggerTitle,
    TriggerSummary,
    HealthIndicator,
    IconWrapper,
    OptionsPosition,
    Options,
    OptionItem,
    OptionHeader,
    OptionTitleRow,
    OptionSummary,
} from './GpuMinerSelect.styles';

interface Props {
    miners: CpuMinerType[];
    selectedMiner?: CpuMinerType;
    onChange: (minerType: CpuMinerType) => void;
    disabled?: boolean;
}

export function CpuMinerSelect({ miners, selectedMiner, onChange, disabled }: Props) {
    const { t } = useTranslation('settings', { useSuspense: false });
    const [isOpen, setIsOpen] = useState(false);
    const [activeIndex, setActiveIndex] = useState<number | null>(null);
    const listRef = useRef<(HTMLElement | null)[]>([]);

    const { update, refs, elements, context, floatingStyles } = useFloating({
        open: isOpen,
        onOpenChange: setIsOpen,
        placement: 'bottom-start',
        middleware: [offset({ mainAxis: 5 })],
    });

    const click = useClick(context, { enabled: !disabled });
    const dismiss = useDismiss(context);
    const role = useRole(context, { role: 'listbox' });
    const listNavigation = useListNavigation(context, {
        listRef,
        activeIndex,
        onNavigate: setActiveIndex,
        loop: true,
    });

    const { getReferenceProps, getFloatingProps, getItemProps } = useInteractions([
        click,
        dismiss,
        role,
        listNavigation,
    ]);

    useEffect(() => {
        if (isOpen && elements.reference && elements.floating) {
            return autoUpdate(elements.reference, elements.floating, update, {
                layoutShift: false,
                ancestorResize: false,
            });
        }
    }, [isOpen, elements, update]);

    useEffect(() => {
        if (isOpen) {
            const selectedIndex = miners.findIndex((miner) => miner === selectedMiner);
            setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0);
        } else {
            setActiveIndex(null);
        }
    }, [isOpen, miners, selectedMiner]);

    const handleMinerSelect = useCallback(
        (minerType: CpuMinerType) => {
            onChange(minerType);
            setIsOpen(false);
        },
        [onChange]
    );

    return (
        <Wrapper>
            <TriggerWrapper
                ref={refs.setReference}
                {...getReferenceProps()}
                $isHealthy={true}
                $hasSelection={!!selectedMiner}
                $disabled={disabled}
                role="combobox"
                aria-expanded={isOpen}
                aria-haspopup="listbox"
                aria-disabled={disabled}
                tabIndex={disabled ? -1 : 0}
            >
                <TriggerContent>
                    <TriggerTitle>
                        <HealthIndicator $isHealthy={true} />
                        <Typography variant="span">{selectedMiner ?? t('cpu-miner-select-placeholder')}</Typography>
                    </TriggerTitle>
                    {selectedMiner && <TriggerSummary>{t(`cpu-miner-description.${selectedMiner}`)}</TriggerSummary>}
                </TriggerContent>
                <IconWrapper>
                    <HiOutlineSelector />
                </IconWrapper>
            </TriggerWrapper>
            {isOpen && (
                <FloatingFocusManager context={context} modal={true} initialFocus={activeIndex || 0}>
                    <OptionsPosition ref={refs.setFloating} {...getFloatingProps()} style={floatingStyles}>
                        <Options role="listbox">
                            {miners.map((miner, index) => {
                                const selected = miner === selectedMiner;
                                const isActive = activeIndex === index;
                                return (
                                    <OptionItem
                                        ref={(node) => {
                                            listRef.current[index] = node;
                                        }}
                                        key={miner}
                                        onKeyDown={(e) => {
                                            if (e.key === 'Enter' || e.key === ' ') {
                                                e.preventDefault();
                                                e.stopPropagation();
                                                handleMinerSelect(miner);
                                            }
                                        }}
                                        $selected={selected}
                                        $isActive={isActive}
                                        $isHealthy={true}
                                        role="option"
                                        aria-selected={selected}
                                        tabIndex={isActive ? 0 : -1}
                                        {...getItemProps({
                                            onClick() {
                                                handleMinerSelect(miner);
                                            },
                                        })}
                                    >
                                        <OptionHeader>
                                            <OptionTitleRow>
                                                <HealthIndicator $isHealthy={true} />
                                                <Typography variant="span">{miner}</Typography>
                                            </OptionTitleRow>
                                            {selected && (
                                                <IconWrapper>
                                                    <CheckSvg />
                                                </IconWrapper>
                                            )}
                                        </OptionHeader>
                                        <OptionSummary>{t(`cpu-miner-description.${miner}`)}</OptionSummary>
                                    </OptionItem>
                                );
                            })}
                        </Options>
                    </OptionsPosition>
                </FloatingFocusManager>
            )}
        </Wrapper>
    );
}
