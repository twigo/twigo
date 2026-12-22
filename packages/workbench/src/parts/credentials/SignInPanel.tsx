import type { ComponentProps } from "react";
import { X } from "lucide-react";
import { IconButton } from "@twigo/ui";
import { useWorkbench } from "../../react";
import { useHandOnFocus } from "../useHandOnFocus";
import { SignInBody } from "./SignIn";
import { useSignIn } from "./useSignIn";

/**
 * What a sign-in needs, by the words for its run, which show and hide it: over
 * them in the side bar's foot, or under the window's top row while the side bar
 * is hidden. Not a popover: a popover's dismissable layer takes Escape for
 * itself, and the code must stay in view while the person works elsewhere, in
 * Twigo or a browser. It takes no focus, and closes from its close button, those
 * words, or a run that succeeds; a failure seen in the space opens it again.
 */
export function SignInPanel({ className }: { className: string }) {
  const { credentials } = useWorkbench();
  const run = useSignIn();
  if (!run || !credentials.panelOpen) return null;
  return <OpenPanel {...run} className={className} />;
}

function OpenPanel({
  className,
  ...run
}: ComponentProps<typeof SignInBody> & { className: string }) {
  const { credentials } = useWorkbench();
  const ref = useHandOnFocus<HTMLElement>();
  return (
    <section ref={ref} aria-label="Sign in" className={className}>
      <IconButton
        icon={X}
        label="Hide"
        className="absolute top-2 right-2"
        onClick={() => {
          credentials.setPanelOpen(false);
        }}
      />
      <SignInBody {...run} />
    </section>
  );
}
