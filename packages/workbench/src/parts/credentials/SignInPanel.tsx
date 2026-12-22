import type { ComponentProps } from "react";
import { X } from "lucide-react";
import { IconButton } from "@twigo/ui";
import { useWorkbench } from "../../react";
import { useHandOnFocus } from "../useHandOnFocus";
import { SignInBody } from "./SignIn";
import { useSignIn } from "./useSignIn";

/**
 * The sign-in panel, under the title bar's right end, whose words for the run
 * show and hide it. Not a popover: a popover's dismissable layer takes Escape
 * for itself, and the code must stay in view while the person works elsewhere,
 * in Twigo or a browser. It takes no focus, and closes from its close button,
 * the title bar, or a run that succeeds; a failure seen in the space opens it
 * again. It is drawn beside the title bar, not in it, since what lies in it
 * drags the window.
 */
export function SignInPanel() {
  const { credentials } = useWorkbench();
  const run = useSignIn();
  if (!run || !credentials.panelOpen) return null;
  return <OpenPanel {...run} />;
}

function OpenPanel(run: ComponentProps<typeof SignInBody>) {
  const { credentials } = useWorkbench();
  const ref = useHandOnFocus<HTMLElement>();
  return (
    <section
      ref={ref}
      aria-label="Sign in"
      className="absolute top-full right-2 z-50 mt-1 w-96 max-w-[calc(100%-1rem)] rounded-lg border border-border bg-popover/90 p-3 text-popover-foreground shadow-lg backdrop-blur-xl"
    >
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
