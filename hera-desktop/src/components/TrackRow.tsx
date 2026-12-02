import { useSortable } from '@dnd-kit/sortable';
import * as stylex from '@stylexjs/stylex';
import type React from 'react';

import type { Track } from '../generated/typings';
import useFormattedDuration from '../hooks/useFormattedDuration';
import { usePlayerState } from '../hooks/usePlayer';
import {
  cancelHoverPrewarm,
  scheduleHoverPrewarm,
  type TrackWithScanMeta,
  useScannerStore,
} from '../lib/scanner-v3';
import PlayingIndicator from './PlayingIndicator';

export type TrackRowEvents = {
  onTrackSelect: (
    event: React.MouseEvent,
    trackID: string,
    trackIndex: number,
  ) => void;
  onContextMenu: (
    event: React.MouseEvent,
    trackID: string,
    trackIndex: number,
  ) => void;
  onPlaybackStart: (trackID: string) => void;
};

type Props = {
  selected: boolean;
  hasSelectedAbove?: boolean;
  track: Track;
  index: number;
  isPlaying?: boolean;
  draggable?: boolean;
  simplified?: boolean;
  showArtistInTitle?: boolean;
  style?: React.CSSProperties;
} & TrackRowEvents;

const CUE_SLOTS = [
  { num: 1, label: '1:Intro', color: '#22c55e' },
  { num: 2, label: '2:Quiebre', color: '#38bdf8' },
  { num: 3, label: '3:Drop', color: '#ef4444' },
  { num: 4, label: '4:Salida', color: '#f59e0b' },
] as const;

export default function TrackRow(props: Props) {
  const {
    track,
    index,
    selected,
    draggable,
    onTrackSelect,
    onContextMenu,
    onPlaybackStart,
  } = props;

  const duration = useFormattedDuration(track.duration);

  const tMeta = track as TrackWithScanMeta & { copy_count?: number };
  const copyCount = tMeta.copy_count ?? 1;
  const scanLevel = tMeta.scan_level;
  const isUnanalyzed = scanLevel === 0;
  const isQuarantined = scanLevel != null && scanLevel < 0;
  const hasBpm =
    !isUnanalyzed && !isQuarantined && track.bpm != null && track.bpm > 0;
  const hasCamelot =
    !isUnanalyzed &&
    !isQuarantined &&
    Boolean(track.camelot && track.camelot.trim().length > 0);
  const isPendingDsp = isUnanalyzed && (!hasBpm || !hasCamelot);
  const hasFullCues =
    (scanLevel ?? 0) >= 2 ||
    (track.hot_cues != null && track.hot_cues.length >= 4);
  const isFreshGlow = useScannerStore((s) =>
    Boolean(s.recentlyUpdatedIds[track.id]),
  );
  const isRowLoading = usePlayerState(
    (s) =>
      s.loadingTrackId === track.id ||
      (props.isPlaying === true && s.isBuffering),
  );

  const {
    attributes,
    listeners,
    setNodeRef,
    isDragging,
    isOver,
    activeIndex,
    overIndex,
  } = useSortable({
    id: props.track.id,
    disabled: !draggable,
    data: {
      type: 'playlist-track',
      index,
    },
  });

  const isEvenRow = index % 2 === 0;
  const isSelectedWithSelectedAbove =
    selected && props.hasSelectedAbove === true;
  const isDropIndicatorVisible = isOver && !isDragging;
  const isDropAbove = isOver && overIndex < activeIndex;
  const isDropBelow = isOver && overIndex > activeIndex;

  return (
    // oxlint-disable-next-line jsx_a11y/click-events-have-key-events - given by ...listeners
    <li
      onDoubleClick={() => onPlaybackStart(track.id)}
      onMouseEnter={() => scheduleHoverPrewarm(track.id)}
      onMouseLeave={cancelHoverPrewarm}
      onMouseDown={(e) => onTrackSelect(e, track.id, index)}
      onClick={(e) => onTrackSelect(e, track.id, index)}
      onContextMenu={(e) => onContextMenu(e, track.id, index)}
      data-is-playing={props.isPlaying === true}
      data-track-id={track.id}
      ref={setNodeRef}
      {...listeners}
      {...attributes}
      aria-disabled="false"
      aria-selected={selected}
      role="option"
      {...stylex.props(
        trackStyles.track,
        isEvenRow && trackStyles.trackEvenRow,
        selected && trackStyles.trackSelected,
        isFreshGlow && !selected && trackStyles.trackFreshGlow,
        isSelectedWithSelectedAbove && trackStyles.selectedWithSelectedAbove,
        isDragging && trackStyles.isDragging,
        isDropIndicatorVisible && trackStyles.isDraggedOver,
        isDropAbove && trackStyles.isDraggedOverAbove,
        isDropBelow && trackStyles.isDraggedOverBelow,
      )}
      style={props.style}
    >
      <div {...stylex.props(cellStyles.cell, cellStyles.trackPlaying)}>
        {props.isPlaying || isRowLoading ? (
          <PlayingIndicator isBufferingOverride={isRowLoading} />
        ) : null}
      </div>
      <div {...stylex.props(cellStyles.cell, cellStyles.title)}>
        <span {...stylex.props(cellStyles.titleText)}>{track.title}</span>
        {copyCount > 1 && (
          <span
            {...stylex.props(cellStyles.badgeCopies)}
            title={`${copyCount} copias físicas en distintas carpetas`}
          >
            ×{copyCount}
          </span>
        )}
        {track.is_video === true && (
          <span
            {...stylex.props(cellStyles.badgeVideo)}
            title="Pista de Video (Crate mixto)"
          >
            VIDEO
          </span>
        )}
        {track.has_audio_skips === true && (
          <span
            {...stylex.props(cellStyles.badgeGlitch)}
            title="Detectado posible salto / CD rayado"
          >
            Salto
          </span>
        )}
        {track.is_variable_bpm === true && (
          <span
            {...stylex.props(cellStyles.badgeVariableBpm)}
            title={
              track.entry_bpm != null && track.exit_bpm != null
                ? `BPM variable: ${track.entry_bpm.toFixed(1)} -> ${track.exit_bpm.toFixed(1)}`
                : 'BPM variable en vivo'
            }
          >
            BPM~
          </span>
        )}
        {(track.has_intro_vocals === true ||
          track.has_outro_vocals === true) && (
          <span
            {...stylex.props(cellStyles.badgeVocalClash)}
            title={
              track.has_intro_vocals && track.has_outro_vocals
                ? 'Riesgo de choque vocal: voz en intro y outro'
                : track.has_intro_vocals
                  ? 'Riesgo de choque vocal: voz en intro'
                  : 'Riesgo de choque vocal: voz en outro'
            }
          >
            {track.has_intro_vocals && track.has_outro_vocals
              ? 'Voz I/O'
              : track.has_intro_vocals
                ? 'Voz Intro'
                : 'Voz Outro'}
          </span>
        )}
        {track.is_own_production === true && (
          <span
            {...stylex.props(cellStyles.badgeOwnProd)}
            title="Producción propia / Studio Bounce"
          >
            Propia
          </span>
        )}
        {track.has_bpm_trust_diff === true && (
          <span
            {...stylex.props(cellStyles.badgeBpmDiff)}
            title={
              track.legacy_bpm != null
                ? `Diferencia BPM vs etiqueta externa (${track.legacy_bpm.toFixed(1)} BPM)`
                : 'Diferencia BPM detectada respecto a etiqueta externa'
            }
          >
            Diff BPM
          </span>
        )}
        {props.showArtistInTitle === true && track.artists.length > 0 && (
          <span {...stylex.props(cellStyles.artistInTitle)}>
            {'— '}
            {track.artists.join(', ')}
          </span>
        )}
      </div>
      {props.simplified !== true && (
        <>
          <div {...stylex.props(cellStyles.cell, cellStyles.bpm)}>
            {hasBpm ? (
              track.bpm!.toFixed(1)
            ) : isPendingDsp ? (
              <span
                {...stylex.props(cellStyles.bpmPending)}
                title="Pendiente de análisis BPM"
              >
                --
              </span>
            ) : (
              '—'
            )}
          </div>
          <div {...stylex.props(cellStyles.cell, cellStyles.camelot)}>
            {hasCamelot ? (
              <span
                {...stylex.props(
                  cellStyles.camelotBadge,
                  selected && cellStyles.camelotBadgeSelected,
                )}
              >
                {track.camelot}
              </span>
            ) : (
              <span
                {...stylex.props(cellStyles.camelotPending)}
                title="Detectando tono armónico…"
              >
                ···
              </span>
            )}
          </div>
          <div
            {...stylex.props(cellStyles.cell, cellStyles.hotCues)}
            title="Puntos: Entrada · Calma · Clímax · Salida"
          >
            <div
              {...stylex.props(cellStyles.cueRail)}
              style={{
                opacity: hasFullCues ? 1 : 0.22,
                transition: 'opacity 0.25s ease',
              }}
            >
              {CUE_SLOTS.map((cue) => (
                <span
                  key={cue.num}
                  {...stylex.props(cellStyles.cueDot)}
                  style={{ backgroundColor: cue.color }}
                />
              ))}
            </div>
          </div>
        </>
      )}
      <div
        {...stylex.props(
          cellStyles.cell,
          cellStyles.duration,
          track.duration === 0 && cellStyles.durationPending,
          props.simplified === true && cellStyles.rightAligned,
        )}
      >
        {track.duration === 0 ? '--:--' : duration}
      </div>
      {props.simplified !== true && (
        <>
          <div {...stylex.props(cellStyles.cell, cellStyles.artist)}>
            {track.artists.join(', ')}
          </div>
          <div {...stylex.props(cellStyles.cell, cellStyles.album)}>
            {track.album}
          </div>
          <div {...stylex.props(cellStyles.cell, cellStyles.genre)}>
            {track.genres.join(', ')}
          </div>
        </>
      )}
    </li>
  );
}

const trackStyles = stylex.create({
  track: {
    position: 'relative',
    display: 'flex',
    borderTopWidth: '1px',
    borderTopStyle: 'solid',
    borderTopColor: 'transparent',
    borderBottomWidth: '1px',
    borderBottomStyle: 'solid',
    borderBottomColor: 'rgba(35, 42, 54, 0.45)',
    backgroundColor: 'var(--tracks-bg-even)',
    alignItems: 'center',
    maxWidth: '100%',
  },
  trackEvenRow: {
    backgroundColor: 'var(--tracks-bg-odd)',
  },
  trackSelected: {
    backgroundColor: 'var(--active-item-bg)',
    color: 'var(--active-item-color)',
  },
  trackFreshGlow: {
    backgroundColor: 'rgba(20, 184, 166, 0.11)',
    transition: 'background-color 0.55s ease-out',
  },
  selectedWithSelectedAbove: {
    borderTopColor: 'rgba(45, 212, 191, 0.24)',
  },
  isDragging: {
    opacity: 0.5,
  },
  isDraggedOver: {
    '::after': {
      pointerEvents: 'none',
      position: 'absolute',
      zIndex: 1,
      display: 'block',
      width: '100%',
      content: '""',
      height: '2px',
      backgroundColor: 'var(--main-color)',
    },
  },
  isDraggedOverAbove: {
    '::after': {
      top: '-1px',
    },
  },
  isDraggedOverBelow: {
    '::after': {
      bottom: '-1px',
    },
  },
});

const cellStyles = stylex.create({
  cell: {
    borderLeftWidth: '1px',
    borderLeftStyle: 'solid',
    borderLeftColor: 'transparent',
    paddingRight: '6px',
    paddingLeft: '6px',
    cursor: 'default',
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    lineHeight: '24px',
  },
  trackPlaying: {
    width: '30px',
    flexShrink: 0,
  },
  title: {
    flexGrow: 1,
    flexShrink: 1,
    flexBasis: '0%',
    minWidth: 0,
    display: 'flex',
    alignItems: 'baseline',
    rowGap: '4px',
    columnGap: '4px',
  },
  titleText: {
    minWidth: 0,
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
    fontWeight: 500,
  },
  artistInTitle: {
    color: 'var(--text-muted)',
    fontSize: '0.85em',
    flexShrink: 1,
    minWidth: 0,
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
  },
  badgeVideo: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.04em',
    color: '#38bdf8',
    backgroundColor: 'rgba(56, 189, 248, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(56, 189, 248, 0.3)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeGlitch: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.03em',
    color: '#f87171',
    backgroundColor: 'rgba(239, 68, 68, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(239, 68, 68, 0.35)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeVariableBpm: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.03em',
    color: '#f59e0b',
    backgroundColor: 'rgba(245, 158, 11, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(245, 158, 11, 0.35)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeVocalClash: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.03em',
    color: '#fb7185',
    backgroundColor: 'rgba(244, 63, 94, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(244, 63, 94, 0.35)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeOwnProd: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.03em',
    color: '#2dd4bf',
    backgroundColor: 'rgba(20, 184, 166, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(20, 184, 166, 0.35)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeCopies: {
    fontSize: '10px',
    fontWeight: 600,
    fontVariantNumeric: 'tabular-nums',
    color: '#8e98a8',
    backgroundColor: '#171c24',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: '#232a36',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  badgeBpmDiff: {
    fontSize: '9.5px',
    fontWeight: 700,
    letterSpacing: '0.03em',
    color: '#38bdf8',
    backgroundColor: 'rgba(56, 189, 248, 0.12)',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(56, 189, 248, 0.3)',
    borderRadius: '4px',
    paddingBlock: '1px',
    paddingInline: '5px',
    flexShrink: 0,
  },
  duration: {
    width: '70px',
    minWidth: '70px',
    flexShrink: 0,
    fontVariantNumeric: 'tabular-nums',
    color: '#8e98a8',
  },
  durationPending: {
    color: '#64748b',
  },
  artist: {
    width: '16%',
    flexShrink: 0,
    color: '#8e98a8',
  },
  album: {
    width: '14%',
    flexShrink: 0,
    color: '#8e98a8',
  },
  genre: {
    width: '12%',
    flexShrink: 0,
    color: '#8e98a8',
  },
  bpm: {
    width: '66px',
    minWidth: '66px',
    flexShrink: 0,
    fontVariantNumeric: 'tabular-nums',
    fontWeight: 600,
    color: '#edeff3',
  },
  bpmPending: {
    color: '#64748b',
    fontWeight: 400,
  },
  camelot: {
    width: '58px',
    minWidth: '58px',
    flexShrink: 0,
    display: 'flex',
    alignItems: 'center',
  },
  camelotBadge: {
    display: 'inline-flex',
    alignItems: 'center',
    justifyContent: 'center',
    paddingBlock: '1px',
    paddingInline: '6px',
    borderRadius: '4px',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: 'rgba(20, 184, 166, 0.28)',
    fontSize: '11px',
    fontWeight: 600,
    lineHeight: 1.35,
    fontVariantNumeric: 'tabular-nums',
    backgroundColor: 'rgba(20, 184, 166, 0.12)',
    color: '#2dd4bf',
  },
  camelotBadgeSelected: {
    backgroundColor: 'rgba(12, 14, 18, 0.55)',
    borderColor: 'rgba(45, 212, 191, 0.45)',
    color: '#2dd4bf',
  },
  camelotPending: {
    display: 'inline-flex',
    alignItems: 'center',
    justifyContent: 'center',
    paddingBlock: '1px',
    paddingInline: '6px',
    borderRadius: '4px',
    borderWidth: '1px',
    borderStyle: 'solid',
    borderColor: '#232a36',
    fontSize: '11px',
    fontWeight: 600,
    lineHeight: 1.35,
    fontVariantNumeric: 'tabular-nums',
    backgroundColor: 'rgba(23, 28, 36, 0.7)',
    color: '#64748b',
  },
  hotCues: {
    width: '76px',
    minWidth: '76px',
    flexShrink: 0,
    display: 'flex',
    alignItems: 'center',
  },
  cueRail: {
    display: 'inline-flex',
    alignItems: 'center',
    columnGap: '6px',
    lineHeight: 1,
  },
  cueDot: {
    width: '6.5px',
    height: '6.5px',
    borderRadius: '999px',
  },
  rightAligned: {
    textAlign: 'right',
    paddingRight: '8px',
  },
});
