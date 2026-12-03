import { keepLogs } from "./host.ts";

export default function teardown() {
  keepLogs();
}
