import type { ComponentProps } from "react"
import { Search } from "lucide-react"

export function DesignSearchInput({ children, ...props }: ComponentProps<"input">) {
  return <div className="search design-field">
    <Search size={15} aria-hidden="true"/>
    <input {...props} type="search"/>
    {children}
  </div>
}

export function DesignInput({ className = "", ...props }: ComponentProps<"input">) {
  if (props.type === "range") return <input {...props} className={className}/>
  return <input {...props} className={`design-field numeric-field ${className}`}/>
}
