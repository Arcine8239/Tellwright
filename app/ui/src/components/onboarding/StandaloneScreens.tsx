import React from "react";
import { usePermissions } from "./usePermissions";
import { Permissions } from "./screens/Permissions";

/** An onboarding screen reused later: a revoked permission (macOS, d161). */

export const ReturningPermissions: React.FC<{ onComplete: () => void }> = ({
  onComplete,
}) => {
  const permissions = usePermissions(false);
  if (!permissions.checked) return null;
  return <Permissions permissions={permissions} onContinue={onComplete} />;
};
