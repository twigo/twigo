import { useEffect, useRef } from "react";

interface Buffers {
  buffer(uri: string, make: () => { model: unknown; view: unknown }): unknown;
}

interface Focus {
  register(uri: string, target: { focus(): void }): () => void;
}

export interface StandInProps {
  readonly uri: string;
  readonly buffers?: Buffers;
  readonly focus?: Focus;
  readonly label: string;
}

export function TextStandIn({ uri, buffers, focus, label }: StandInProps) {
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    buffers?.buffer(uri, () => ({
      model: { dispose: () => undefined },
      view: null,
    }));
    return focus?.register(uri, {
      focus: () => {
        field.current?.focus();
      },
    });
  }, [uri, buffers, focus]);
  return <textarea ref={field} aria-label={label} />;
}
