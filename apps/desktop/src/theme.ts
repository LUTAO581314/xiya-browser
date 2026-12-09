import type { AccentId, ThemeId } from './types';

export const ACCENTS: Record<
  AccentId,
  { name: string; hex: string; fg: string; softDark: string; softLight: string; glowLight: string }
> = {
  indigo: {
    name: '曜石靛蓝',
    hex: '#4F46E5',
    fg: '#FFFFFF',
    softDark: 'rgba(79,70,229,0.20)',
    softLight: 'rgba(79,70,229,0.12)',
    glowLight: 'rgba(79,70,229,0.16)'
  },
  emerald: {
    name: '翡翠科技绿',
    hex: '#10B981',
    fg: '#052E16',
    softDark: 'rgba(16,185,129,0.20)',
    softLight: 'rgba(16,185,129,0.14)',
    glowLight: 'rgba(16,185,129,0.16)'
  },
  sky: {
    name: '极光青蓝',
    hex: '#0EA5E9',
    fg: '#FFFFFF',
    softDark: 'rgba(14,165,233,0.20)',
    softLight: 'rgba(14,165,233,0.13)',
    glowLight: 'rgba(14,165,233,0.16)'
  },
  amber: {
    name: '暖金琥珀',
    hex: '#F59E0B',
    fg: '#1F1300',
    softDark: 'rgba(245,158,11,0.20)',
    softLight: 'rgba(245,158,11,0.15)',
    glowLight: 'rgba(245,158,11,0.16)'
  }
};

export const WINDOW_COLORS = ['#EC4899', '#3B82F6', '#10B981', '#F59E0B', '#8B5CF6', '#64748B'];

export function applyThemeTokens(theme: ThemeId, accentId: AccentId) {
  const root = document.documentElement;
  const ac = ACCENTS[accentId] || ACCENTS.indigo;

  root.style.setProperty('--accent', ac.hex);
  root.style.setProperty('--accent-fg', ac.fg);

  if (theme === 'darkA') {
    root.style.setProperty('--bg-window', '#0B0D12');
    root.style.setProperty('--bg-titlebar', '#0F1219');
    root.style.setProperty('--bg-sidebar', '#10131B');
    root.style.setProperty('--bg-surface', '#141822');
    root.style.setProperty('--bg-subtle', '#0F131C');
    root.style.setProperty('--bg-chip', '#1C2230');
    root.style.setProperty('--border', '#252B3B');
    root.style.setProperty('--text', '#F1F5F9');
    root.style.setProperty('--muted', '#8B95A7');
    root.style.setProperty('--accent-soft', ac.softDark);
    root.style.setProperty('--bg-glow', 'radial-gradient(650px circle at 25% 0%, rgba(255,255,255,0.035), transparent 60%)');
    root.style.setProperty('--card-radius', '10px');
    root.style.setProperty('--btn-radius', '8px');
    root.style.setProperty('--success', '#22C55E');
    root.style.setProperty('--warning', '#F59E0B');
    root.style.setProperty('--danger', '#EF4444');
    root.style.setProperty('--blur', 'none');
  } else {
    root.style.setProperty('--bg-window', '#F4F6FB');
    root.style.setProperty('--bg-titlebar', 'rgba(255,255,255,0.82)');
    root.style.setProperty('--bg-sidebar', 'rgba(255,255,255,0.72)');
    root.style.setProperty('--bg-surface', 'rgba(255,255,255,0.92)');
    root.style.setProperty('--bg-subtle', '#EEF2F8');
    root.style.setProperty('--bg-chip', '#E9EEF7');
    root.style.setProperty('--border', '#E3E8F2');
    root.style.setProperty('--text', '#0F172A');
    root.style.setProperty('--muted', '#64748B');
    root.style.setProperty('--accent-soft', ac.softLight);
    root.style.setProperty('--bg-glow', `radial-gradient(760px circle at 50% -12%, ${ac.glowLight}, transparent 62%)`);
    root.style.setProperty('--card-radius', '14px');
    root.style.setProperty('--btn-radius', '10px');
    root.style.setProperty('--success', '#16A34A');
    root.style.setProperty('--warning', '#D97706');
    root.style.setProperty('--danger', '#DC2626');
    root.style.setProperty('--blur', 'blur(12px)');
  }
}
