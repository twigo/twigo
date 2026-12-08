import { useEffect, useRef } from "react";

interface Buffers {
  buffer(
    uri: string,
    make: () => { model: unknown; view: unknown; focus?: () => void },
  ): { focus?: () => void };
  takeFocus(uri: string): boolean;
}

export interface StandInProps {
  readonly uri: string;
  readonly buffers?: Buffers;
  readonly label: string;
}

export function TextStandIn({ uri, buffers, label }: StandInProps) {
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    const buffer = buffers?.buffer(uri, () => ({
      model: { dispose: () => undefined },
      view: null,
    }));
    if (buffer) {
      buffer.focus = () => {
        field.current?.focus();
      };
    }
    if (buffers?.takeFocus(uri)) field.current?.focus();
    return () => {
      if (buffer) buffer.focus = undefined;
    };
  }, [uri, buffers]);
  return <textarea ref={field} aria-label={label} />;
}
