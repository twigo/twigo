import * as React from "react";
import { Slot } from "radix-ui";
import { cva, type VariantProps } from "class-variance-authority";
import { Loader2 } from "lucide-react";

import { cn } from "../lib/cn";
import { Tooltip, TooltipTrigger, TooltipContent } from "./tooltip";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-md text-sm font-medium transition-[transform,background-color,border-color,color] duration-100 ease-[var(--ease-out)] active:scale-[0.97] focus-visible:outline-none focus-visible:shadow-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-60 disabled:saturate-50 [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default:
          "bg-primary text-primary-foreground shadow-[inset_0_1px_0_rgb(255_255_255/0.08)] hover:bg-primary/90",
        brand:
          "bg-brand-fill text-brand-foreground shadow-[inset_0_1px_0_rgb(255_255_255/0.2)] hover:bg-brand-fill/90",
        destructive:
          "bg-destructive text-destructive-foreground shadow-[inset_0_1px_0_rgb(255_255_255/0.15)] hover:bg-destructive/90",
        outline:
          "bg-transparent shadow-[inset_0_0_0_1px_color-mix(in_oklab,var(--content)_12%,transparent)] hover:bg-accent hover:text-accent-foreground hover:shadow-[inset_0_0_0_1px_color-mix(in_oklab,var(--content)_22%,transparent)]",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-secondary/80",
        ghost: "hover:bg-accent hover:text-accent-foreground",
      },
      size: {
        default: "h-8 px-3 py-1",
        sm: "h-6.5 rounded-md px-2 text-xs font-normal",
        lg: "h-9 rounded-md px-4",
        icon: "size-8",
        "icon-sm": "size-6 [&_svg]:size-3.5",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);

function Button({
  className,
  variant,
  size,
  asChild = false,
  tooltip,
  isLoading = false,
  disabled,
  children,
  ...props
}: React.ComponentProps<"button"> &
  VariantProps<typeof buttonVariants> & {
    asChild?: boolean;
    tooltip?: React.ReactNode;
    isLoading?: boolean;
  }) {
  const Comp = asChild ? Slot.Root : "button";
  // asChild expects a single child, so a load only applies to real buttons.
  const loading = isLoading && !asChild;
  const button = (
    <Comp
      data-slot="button"
      className={cn(
        buttonVariants({ variant, size, className }),
        loading && "pointer-events-none opacity-60 saturate-50",
      )}
      disabled={disabled}
      aria-busy={isLoading || undefined}
      {...props}
      // Not `disabled`, which drops the focus the button holds to the page.
      {...(loading && {
        "aria-disabled": true,
        onClick: (event: React.MouseEvent) => {
          event.preventDefault();
        },
      })}
    >
      {loading ? (
        <>
          <Loader2 className="animate-spin" />
          {children}
        </>
      ) : (
        children
      )}
    </Comp>
  );
  if (tooltip == null) return button;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent>{tooltip}</TooltipContent>
    </Tooltip>
  );
}

export { Button };
