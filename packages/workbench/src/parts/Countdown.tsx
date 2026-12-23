import { useEffect, useState } from "react";
import { countdown } from "../spaces/modes";

/** What is left of an unlock, second by second; Rust ends it by itself. */
export function Countdown({ until }: { until: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      clearInterval(timer);
    };
  }, []);
  return <span className="tabular-nums">{countdown(until - now)}</span>;
}
