import React from "react";

interface SettingsGroupProps {
  title?: string;
  description?: string;
  children: React.ReactNode;
}

/** A heading, then setting rows on one card, as on the AI models page. Menus may leave the card. */
export const SettingsGroup: React.FC<SettingsGroupProps> = ({
  title,
  description,
  children,
}) => {
  return (
    <section className="flex flex-col gap-2">
      {title && (
        <div className="px-1">
          <h2 className="w-subhead">{title}</h2>
          {description && (
            <p className="text-w-label text-w-ink-faint mt-0.5">{description}</p>
          )}
        </div>
      )}
      {/* Important: agent.css and dictation.css load primitives.css again outside its layer, so
          .w-group's own overflow: hidden beat this and cut an open menu off. */}
      <div className="w-group divide-y divide-w-edge overflow-visible! *:px-5 *:last:border-b-0">
        {children}
      </div>
    </section>
  );
};
