import { cn, Skeleton } from "@twigo/ui";

/** The place of a part that is still to come. */
export function Coming({ className }: { className?: string }) {
  return (
    <div aria-busy className={cn("flex flex-col gap-2", className)}>
      <Skeleton className="h-4 w-1/3" />
      <Skeleton className="h-4 w-1/2" />
    </div>
  );
}
