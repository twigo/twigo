/// <reference types="vite/client" />

declare module "virtual:twigo-host" {
  const host: { url: string; token: string };
  export default host;
}
