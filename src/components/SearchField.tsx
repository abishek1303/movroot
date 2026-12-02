import { Search } from "lucide-react";

export function SearchField({
  label,
  placeholder,
  value,
  onValueChange,
  disabled,
  maxLength,
}: {
  label: string;
  placeholder: string;
  value: string;
  onValueChange(value: string): void;
  disabled?: boolean;
  maxLength?: number;
}) {
  return (
    <label className="search-field">
      <Search size={16} aria-hidden="true" />
      <input
        type="search"
        aria-label={label}
        placeholder={placeholder}
        value={value}
        disabled={disabled}
        maxLength={maxLength}
        onInput={(event) => onValueChange(event.currentTarget.value)}
      />
    </label>
  );
}
