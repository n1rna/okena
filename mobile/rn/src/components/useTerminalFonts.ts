/**
 * The terminal's JetBrains Mono faces, loaded through Skia. `null` until the
 * regular face is loaded; the other faces fall back to it while missing.
 */

import { useMemo } from 'react';
import { useFont } from '@shopify/react-native-skia';

import type { TerminalFonts } from './TerminalView';
import { TerminalTheme } from '../theme';

export function useTerminalFonts(): TerminalFonts | null {
  const fontSize = TerminalTheme.defaultFontSize;
  const regular = useFont(require('../../assets/JetBrainsMono-Regular.ttf'), fontSize);
  const bold = useFont(require('../../assets/JetBrainsMono-Bold.ttf'), fontSize);
  const italic = useFont(require('../../assets/JetBrainsMono-Italic.ttf'), fontSize);
  const boldItalic = useFont(require('../../assets/JetBrainsMono-BoldItalic.ttf'), fontSize);
  return useMemo(
    () =>
      regular
        ? {
            regular,
            bold: bold ?? undefined,
            italic: italic ?? undefined,
            boldItalic: boldItalic ?? undefined,
          }
        : null,
    [regular, bold, italic, boldItalic],
  );
}
