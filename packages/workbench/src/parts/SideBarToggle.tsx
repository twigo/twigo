import { PanelLeft } from "lucide-react";
import { IconButton } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { TOGGLE_SIDE_BAR } from "./sideBar";

/** Hides the side bar and shows it, from one place: right after the window's buttons. */
export function SideBarToggle() {
  const { sideBar, commands, keys } = useWorkbench();
  useChanges(sideBar.changes);
  return (
    <IconButton
      icon={PanelLeft}
      label={sideBar.shown ? "Hide the side bar" : "Show the side bar"}
      onClick={() => {
        void commands.execute(TOGGLE_SIDE_BAR, keys.lookup(null));
      }}
    />
  );
}
